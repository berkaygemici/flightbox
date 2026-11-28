//! Event grouping, modelled on Sentry's `newstyle` strategies
//! (`src/sentry/grouping/strategies/newstyle.py`).
//!
//! * Two variants are computed: `app` (only in-app frames contribute) and `system` (all frames).
//!   An issue is keyed by every hash the event produces, so an event matching either joins it.
//! * Strategy precedence as in Sentry: chained exception > threads (exactly one stack) >
//!   top-level stacktrace > message. Exception values and messages are parameterized.
//! * Frames: module (or the file's basename) + function; frames identical to their caller are
//!   ignored (recursion). Sentry's own stack trace rules decide in-app, categories and which frames
//!   take part (`-group`, `^-group`, ...), applied with getsentry/ophio.
//! * An SDK `fingerprint` replaces the default hashes; `{{ default }}` inside it salts them.

pub mod fingerprinting;
pub mod parameterize;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use md5::{Digest, Md5};
use rust_ophio::enhancers::{Cache, Component, Enhancements, ExceptionData, Families, Frame};
use serde_json::Value;
use smol_str::SmolStr;

const SENTRY_ENHANCEMENTS: &str = include_str!("sentry-enhancements.txt");

/// Sentry's built-in stack trace rules, plus a project's own (`groupingEnhancements`) and
/// fingerprint rules (`fingerprintingRules`) once [`Grouper::for_project`] made one. Cheap to
/// clone.
#[derive(Clone)]
pub struct Grouper {
    enhancements: Arc<Enhancements>,
    fingerprints: Arc<Vec<fingerprinting::Rule>>,
    shared: Arc<Mutex<Shared>>,
}

/// Parsed rules per project rules text, and ophio's rule cache.
struct Shared {
    cache: Cache,
    projects: HashMap<(String, String), Grouper>,
}

/// A project's grouping settings, as Sentry's project API names them.
pub fn project_rules(settings: &Value) -> (String, String) {
    let get = |k: &str| settings.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    (get("fingerprintingRules"), get("groupingEnhancements"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupingResult {
    /// Hashes in order of preference; the first one is the primary.
    pub hashes: Vec<String>,
    /// Which variant/strategy produced the primary hash (for the issue's grouping info).
    pub variant: String,
    /// Human-readable description of the contributing values of the primary hash.
    pub components: Vec<String>,
}

/// One frame's values for grouping.
struct FrameValues {
    values: Vec<String>,
    in_app: bool,
    recursion_key: String,
}

impl Default for Grouper {
    fn default() -> Self {
        Self::new()
    }
}

impl Grouper {
    pub fn new() -> Self {
        let mut cache = Cache::new(1000);
        let enhancements =
            Enhancements::parse(SENTRY_ENHANCEMENTS, &mut cache).expect("bundled enhancements parse");
        Grouper {
            enhancements: Arc::new(enhancements),
            fingerprints: Arc::new(Vec::new()),
            shared: Arc::new(Mutex::new(Shared { cache, projects: HashMap::new() })),
        }
    }

    /// This grouper with a project's rules added: stack trace rules after Sentry's built-in ones
    /// (later rules win, as a project's rules extend Sentry's base config), and fingerprint rules.
    pub fn with_rules(&self, fingerprinting: &str, enhancements: &str) -> Result<Grouper, String> {
        if fingerprinting.trim().is_empty() && enhancements.trim().is_empty() {
            return Ok(self.clone());
        }
        let key = (fingerprinting.to_string(), enhancements.to_string());
        let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(g) = shared.projects.get(&key) {
            return Ok(g.clone());
        }
        let fingerprints = fingerprinting::parse(fingerprinting).map_err(|e| format!("fingerprint rules, {e}"))?;
        let mut rules: Vec<_> = self.enhancements.rules().cloned().collect();
        for (n, line) in enhancements.lines().enumerate() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let custom = Enhancements::parse(l, &mut shared.cache).map_err(|e| format!("stack trace rules, line {}: {e}", n + 1))?;
            rules.extend(custom.rules().cloned());
        }
        let g = Grouper { enhancements: Arc::new(Enhancements::new(rules)), fingerprints: Arc::new(fingerprints), shared: self.shared.clone() };
        if shared.projects.len() > 256 {
            shared.projects.clear();
        }
        shared.projects.insert(key, g.clone());
        Ok(g)
    }

    /// The grouper for a project's settings; rules that no longer parse are ignored (they are
    /// checked when saved).
    pub fn for_project(&self, settings: &Value) -> Grouper {
        let (fp, enh) = project_rules(settings);
        self.with_rules(&fp, &enh).unwrap_or_else(|e| {
            tracing::warn!("grouping rules ignored: {e}");
            self.clone()
        })
    }

    /// Everything that changes the event before grouping: classification (in-app, categories)
    /// and then the fingerprint rules, which may match on in-app.
    pub fn prepare(&self, event: &mut Value) {
        self.classify(event);
        fingerprinting::apply(&self.fingerprints, event);
    }

    /// Applies Sentry's classifier rules to every stack trace in the event: sets `in_app` where a
    /// rule decides it (remembering the SDK's value in `data.orig_in_app`) and `data.category`.
    pub fn classify(&self, event: &mut Value) {
        let platform = event_platform(event);
        let exception_data = exception_data(event);
        for_each_stacktrace_mut(event, |st| {
            let Some(frames) = st.get_mut("frames").and_then(Value::as_array_mut) else {
                return;
            };
            let mut match_frames: Vec<Frame> = frames.iter().map(|f| match_frame(f, &platform)).collect();
            let before: Vec<Option<bool>> = match_frames.iter().map(|f| f.in_app).collect();
            self.enhancements.apply_modifications_to_frames(&mut match_frames, &exception_data);
            for ((frame, mf), orig) in frames.iter_mut().zip(&match_frames).zip(before) {
                let Some(obj) = frame.as_object_mut() else { continue };
                if mf.in_app != orig
                    && let Some(in_app) = mf.in_app
                {
                    let data = obj.entry("data").or_insert_with(|| Value::Object(Default::default()));
                    if let Some(d) = data.as_object_mut() {
                        d.entry("orig_in_app").or_insert(match orig {
                            Some(true) => Value::from(1),
                            Some(false) => Value::from(0),
                            None => Value::from(-1),
                        });
                    }
                    obj.insert("in_app".into(), Value::Bool(in_app));
                }
                if let Some(cat) = &mf.category {
                    let data = obj.entry("data").or_insert_with(|| Value::Object(Default::default()));
                    if let Some(d) = data.as_object_mut() {
                        d.insert("category".into(), Value::String(cat.to_string()));
                    }
                }
            }
        });
    }

    /// Computes the event's grouping hashes. Call [`classify`](Self::classify) first.
    pub fn group(&self, event: &Value) -> GroupingResult {
        let default = self.default_grouping(event);
        match fingerprint(event) {
            None => default,
            Some(fp) => {
                let has_default = fp.iter().any(|v| is_default_var(v));
                let mut parts = Vec::new();
                for v in &fp {
                    if is_default_var(v) {
                        continue;
                    }
                    parts.push(resolve_fingerprint_var(v, event));
                }
                if has_default {
                    let hashes = default
                        .hashes
                        .iter()
                        .map(|h| hash_values(std::iter::once(h.clone()).chain(parts.iter().cloned())))
                        .collect();
                    GroupingResult {
                        hashes,
                        variant: format!("{}+fingerprint", default.variant),
                        components: default.components.into_iter().chain(parts).collect(),
                    }
                } else {
                    GroupingResult {
                        hashes: vec![hash_values(parts.iter().cloned())],
                        variant: "custom-fingerprint".into(),
                        components: parts,
                    }
                }
            }
        }
    }

    fn default_grouping(&self, event: &Value) -> GroupingResult {
        let platform = event_platform(event);
        let mut results: Vec<(String, Vec<String>)> = Vec::new();
        for variant in ["app", "system"] {
            if let Some(values) = self.variant_values(event, &platform, variant == "app") {
                results.push((variant.to_string(), values));
            }
        }
        let mut hashes: Vec<String> = Vec::new();
        for (_, values) in &results {
            let h = hash_values(values.iter().cloned());
            if !hashes.contains(&h) {
                hashes.push(h);
            }
        }
        if let Some((variant, values)) = results.into_iter().next() {
            return GroupingResult {
                hashes,
                variant,
                components: values,
            };
        }
        // Nothing contributed (no stack, no message): Sentry's fallback groups everything
        // together; keep at least the event type and level apart.
        let values = vec![
            "fallback".to_string(),
            event.get("type").and_then(Value::as_str).unwrap_or("default").to_string(),
        ];
        GroupingResult {
            hashes: vec![hash_values(values.iter().cloned())],
            variant: "fallback".into(),
            components: values,
        }
    }

    /// Contributing values of one variant, or `None` if nothing in it contributes.
    fn variant_values(&self, event: &Value, platform: &str, app: bool) -> Option<Vec<String>> {
        // 1. Exceptions (a chain is the list in `exception.values`).
        let exceptions = exception_values(event);
        if !exceptions.is_empty() {
            let mut all = Vec::new();
            let mut any = false;
            for exc in &exceptions {
                let (vals, contributes) = self.exception_values(exc, event, platform, app);
                if contributes {
                    any = true;
                    all.extend(vals);
                }
            }
            if any {
                return Some(all);
            }
        }
        // 2. Threads (`threads:v1`): the single crashed thread, else the single current thread,
        //    else the only thread.
        if let Some(threads) = event.pointer("/threads/values").and_then(Value::as_array) {
            let flagged = |k: &str| -> Vec<&Value> {
                threads.iter().filter(|t| t.get(k).and_then(Value::as_bool) == Some(true)).collect()
            };
            let crashed = flagged("crashed");
            let current = flagged("current");
            let pick = if crashed.len() == 1 {
                Some(crashed[0])
            } else if current.len() == 1 {
                Some(current[0])
            } else if threads.len() == 1 {
                Some(&threads[0])
            } else {
                None
            };
            if let Some(st) = pick.and_then(|t| t.get("stacktrace")) {
                let (vals, contributes) = self.stacktrace_values(st, event, platform, app, None);
                if contributes {
                    return Some(prefix("threads", vals));
                }
            }
        }
        // 3. A top-level stack trace.
        if let Some(st) = event.get("stacktrace") {
            let (vals, contributes) = self.stacktrace_values(st, event, platform, app, None);
            if contributes {
                return Some(prefix("stacktrace", vals));
            }
        }
        // 4. The message. It is the same in both variants.
        if let Some(msg) = message_for_grouping(event) {
            return Some(vec![format!("message:{msg}")]);
        }
        // An exception without a contributing stack still groups by type/value in Sentry: the
        // value only gets ignored when the stack contributes, which it did not.
        if !exceptions.is_empty() {
            let mut all = Vec::new();
            for exc in &exceptions {
                if let Some(t) = exc.get("type").and_then(Value::as_str).filter(|_| !is_synthetic(exc)) {
                    all.push(format!("type:{t}"));
                }
                if let Some(v) = exc.get("value").and_then(Value::as_str) {
                    let n = parameterize::trim_lines(&parameterize::parameterize(v));
                    if !n.is_empty() {
                        all.push(format!("value:{n}"));
                    }
                }
            }
            if !all.is_empty() {
                return Some(all);
            }
        }
        None
    }

    /// Values of one exception and whether its stack trace contributed.
    fn exception_values(&self, exc: &Value, event: &Value, platform: &str, app: bool) -> (Vec<String>, bool) {
        let mut vals = Vec::new();
        if let Some(t) = exc.get("type").and_then(Value::as_str)
            && !is_synthetic(exc)
        {
            vals.push(format!("type:{t}"));
        }
        let (st_vals, st_contributes) = match exc.get("stacktrace") {
            Some(st) => self.stacktrace_values(st, event, platform, app, Some(exc)),
            None => (Vec::new(), false),
        };
        if st_contributes {
            vals.extend(st_vals);
            (vals, true)
        } else {
            (vals, false)
        }
    }

    /// Contributing frame values of a stack trace and whether any frame contributed.
    fn stacktrace_values(
        &self,
        st: &Value,
        event: &Value,
        platform: &str,
        app: bool,
        exc: Option<&Value>,
    ) -> (Vec<String>, bool) {
        let Some(frames) = st.get("frames").and_then(Value::as_array) else {
            return (Vec::new(), false);
        };
        if frames.is_empty() {
            return (Vec::new(), false);
        }
        let fvs: Vec<FrameValues> = frames.iter().map(|f| frame_values(f, platform)).collect();
        let mut components: Vec<Component> = fvs
            .iter()
            .enumerate()
            .map(|(i, fv)| {
                let recursive = i > 0 && fvs[i - 1].recursion_key == fv.recursion_key;
                let contributes = !fv.values.is_empty() && !recursive && (!app || fv.in_app);
                Component {
                    contributes: Some(contributes),
                    hint: None,
                }
            })
            .collect();
        let match_frames: Vec<Frame> = frames.iter().map(|f| match_frame(f, platform)).collect();
        let exception_data = exc.map(single_exception_data).unwrap_or_else(|| exception_data(event));
        let result = self
            .enhancements
            .assemble_stacktrace_component(&mut components, &match_frames, &exception_data);
        if !result.contributes {
            return (Vec::new(), false);
        }
        let mut vals = Vec::new();
        for (i, (fv, c)) in fvs.iter().zip(&components).enumerate() {
            // A `+group` rule may re-enable a frame; it still needs values, and the app variant
            // still only takes in-app frames.
            let recursive = i > 0 && fvs[i - 1].recursion_key == fv.recursion_key;
            if c.contributes == Some(true) && !fv.values.is_empty() && !recursive && (!app || fv.in_app) {
                vals.push(format!("frame:{}", fv.values.join("|")));
            }
        }
        let any = !vals.is_empty();
        (vals, any)
    }
}

fn prefix(p: &str, vals: Vec<String>) -> Vec<String> {
    std::iter::once(p.to_string()).chain(vals).collect()
}

fn hash_values(values: impl IntoIterator<Item = String>) -> String {
    let mut h = Md5::new();
    for v in values {
        h.update(v.as_bytes());
        h.update([0u8]);
    }
    hex::encode(h.finalize())
}

pub(crate) fn is_default_var(v: &str) -> bool {
    matches!(v.trim(), "{{ default }}" | "{{default}}")
}

pub(crate) fn resolve_fingerprint_var(v: &str, event: &Value) -> String {
    let inner = v.trim().strip_prefix("{{").and_then(|s| s.strip_suffix("}}")).map(str::trim);
    let Some(var) = inner else {
        return v.to_string();
    };
    let first_exc = exception_values(event).last().cloned().unwrap_or(Value::Null);
    let s = match var {
        "type" | "error.type" => first_exc.get("type").and_then(Value::as_str).map(str::to_string),
        "value" | "error.value" => first_exc.get("value").and_then(Value::as_str).map(str::to_string),
        "message" => message_for_grouping(event),
        "level" => event.get("level").and_then(Value::as_str).map(str::to_string),
        "logger" => event.get("logger").and_then(Value::as_str).map(str::to_string),
        "transaction" => event.get("transaction").and_then(Value::as_str).map(str::to_string),
        "function" | "stack.function" | "module" | "stack.module" => {
            let key = var.trim_start_matches("stack.");
            crash_frame(event).and_then(|f| f.get(key).and_then(Value::as_str).map(str::to_string))
        }
        // The last path segment, as Sentry does.
        "package" | "stack.package" => crash_frame(event)
            .and_then(|f| f.get("package").and_then(Value::as_str).map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string())),
        "path" | "stack.abs_path" => crash_frame(event).and_then(|f| f.get("abs_path").or_else(|| f.get("filename")).and_then(Value::as_str).map(str::to_string)),
        "stack.filename" => crash_frame(event).and_then(|f| f.get("filename").or_else(|| f.get("abs_path")).and_then(Value::as_str).map(str::to_string)),
        t if t.starts_with("tags.") => {
            let want = &t[5..];
            let v = match event.get("tags") {
                Some(Value::Object(o)) => o.get(want).and_then(Value::as_str).map(str::to_string),
                Some(Value::Array(a)) => a
                    .iter()
                    .find(|p| p.get(0).and_then(Value::as_str) == Some(want))
                    .and_then(|p| p.get(1).and_then(Value::as_str).map(str::to_string)),
                _ => None,
            };
            return v.unwrap_or_else(|| format!("<no-value-for-tag-{want}>"));
        }
        _ => None,
    };
    s.unwrap_or_else(|| format!("<no-value-for-{var}>"))
}

/// The innermost frame of the main exception's (or the single thread's) stack trace.
fn crash_frame(event: &Value) -> Option<Value> {
    let excs = exception_values(event);
    excs.last()
        .and_then(|e| e.pointer("/stacktrace/frames"))
        .or_else(|| event.pointer("/threads/values/0/stacktrace/frames"))
        .and_then(Value::as_array)
        .and_then(|f| f.last())
        .cloned()
}

fn fingerprint(event: &Value) -> Option<Vec<String>> {
    let fp = event.get("fingerprint")?.as_array()?;
    let fp: Vec<String> = fp
        .iter()
        .filter_map(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect();
    if fp.is_empty() || (fp.len() == 1 && is_default_var(&fp[0])) {
        None
    } else {
        Some(fp)
    }
}

/// The message used for grouping: `logentry.message` (the template), else `logentry.formatted`,
/// else a legacy string `message`; parameterized and trimmed to two lines.
pub fn message_for_grouping(event: &Value) -> Option<String> {
    let raw = event
        .pointer("/logentry/message")
        .or_else(|| event.pointer("/logentry/formatted"))
        .or_else(|| event.get("message").filter(|m| m.is_string()))
        .or_else(|| event.pointer("/message/message"))
        .or_else(|| event.pointer("/message/formatted"))
        .and_then(Value::as_str)?;
    let n = parameterize::trim_lines(&parameterize::parameterize(raw));
    (!n.is_empty()).then_some(n)
}

pub fn exception_values(event: &Value) -> Vec<Value> {
    event
        .pointer("/exception/values")
        .or_else(|| event.get("exception").filter(|e| e.is_array()))
        .and_then(Value::as_array)
        .map(|v| v.iter().filter(|e| !e.is_null()).cloned().collect())
        .unwrap_or_default()
}

fn is_synthetic(exc: &Value) -> bool {
    exc.pointer("/mechanism/synthetic").and_then(Value::as_bool).unwrap_or(false)
}

pub fn event_platform(event: &Value) -> String {
    event.get("platform").and_then(Value::as_str).unwrap_or("other").to_string()
}

/// Sentry's `get_behavior_family_for_platform` (`src/sentry/stacktraces/platform.py`).
fn family(platform: &str) -> &'static str {
    match platform {
        "objc" | "cocoa" | "swift" | "native" | "c" => "native",
        "javascript" | "node" => "javascript",
        _ => "other",
    }
}

fn norm_path(s: &str) -> SmolStr {
    SmolStr::new(s.replace('\\', "/").to_lowercase())
}

/// The frame as Sentry's matchers see it (`create_match_frame` in `enhancer/matchers.py`).
fn match_frame(f: &Value, platform: &str) -> Frame {
    let p = f.get("platform").and_then(Value::as_str).unwrap_or(platform);
    let s = |k: &str| f.get(k).and_then(Value::as_str);
    Frame {
        category: f.pointer("/data/category").and_then(Value::as_str).map(SmolStr::new),
        family: Families::new(family(p)),
        function: Some(SmolStr::new(
            s("raw_function").filter(|_| p == "csharp").or(s("function")).unwrap_or("<unknown>"),
        )),
        module: s("module").map(SmolStr::new),
        package: s("package").map(norm_path),
        path: s("abs_path").or(s("filename")).map(norm_path),
        in_app: f.get("in_app").and_then(Value::as_bool),
        orig_in_app: None,
    }
}

fn frame_values(f: &Value, platform: &str) -> FrameValues {
    let p = f.get("platform").and_then(Value::as_str).unwrap_or(platform);
    let s = |k: &str| f.get(k).and_then(Value::as_str);
    let mut values = Vec::new();
    // Module takes precedence over the file name.
    if let Some(m) = s("module") {
        values.push(format!("m:{m}"));
    } else if let Some(fname) = s("filename") {
        let base = fname.rsplit(['/', '\\']).next().unwrap_or(fname).to_lowercase();
        if !base.is_empty() && base != "<anonymous>" && base != "[native code]" {
            values.push(format!("f:{base}"));
        }
    }
    let func = if p == "csharp" { s("raw_function").or(s("function")) } else { s("function").or(s("raw_function")) };
    if let Some(func) = func
        && !(family(p) == "native" && (func == "<redacted>" || func == "<unknown>"))
    {
        values.push(format!("fn:{}", trim_native_function(func, p)));
    }
    let recursion_key = ["abs_path", "package", "module", "filename", "function", "lineno", "colno"]
        .iter()
        .map(|k| f.get(*k).map(|v| v.to_string()).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\u{1}");
    FrameValues {
        values,
        in_app: f.get("in_app").and_then(Value::as_bool).unwrap_or(false),
        recursion_key,
    }
}

/// Native symbols carry argument lists and return types that differ between compilers and
/// builds; Sentry trims them (`trim_function_name`). Keep the qualified name only.
fn trim_native_function(func: &str, platform: &str) -> String {
    if family(platform) != "native" {
        return func.to_string();
    }
    // Drop the parameter list `(...)` at the end (keeping Objective-C `-[A b]` intact).
    let mut out = func.to_string();
    if !out.starts_with("-[") && !out.starts_with("+[") {
        let mut depth = 0i32;
        let mut cut = None;
        for (i, ch) in out.char_indices().rev() {
            match ch {
                ')' => depth += 1,
                '(' => {
                    depth -= 1;
                    if depth == 0 {
                        cut = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(i) = cut
            && i > 0
        {
            out.truncate(i);
        }
        // Return type: `int __cdecl foo` → `foo`.
        if let Some(pos) = out.rfind(' ')
            && !out[pos..].contains('<')
        {
            out = out[pos + 1..].to_string();
        }
    }
    out
}

fn single_exception_data(exc: &Value) -> ExceptionData {
    ExceptionData {
        ty: exc.get("type").and_then(Value::as_str).map(SmolStr::new),
        value: exc.get("value").and_then(Value::as_str).map(SmolStr::new),
        mechanism: exc.pointer("/mechanism/type").and_then(Value::as_str).map(SmolStr::new),
    }
}

fn exception_data(event: &Value) -> ExceptionData {
    exception_values(event).last().map(single_exception_data).unwrap_or_default()
}

/// Calls `f` for every stack trace object in the event (exceptions, threads, top level).
pub fn for_each_stacktrace_mut(event: &mut Value, mut f: impl FnMut(&mut Value)) {
    if let Some(values) = event.pointer_mut("/exception/values").and_then(Value::as_array_mut) {
        for exc in values {
            if let Some(st) = exc.get_mut("stacktrace") {
                f(st);
            }
        }
    }
    if let Some(threads) = event.pointer_mut("/threads/values").and_then(Value::as_array_mut) {
        for t in threads {
            if let Some(st) = t.get_mut("stacktrace") {
                f(st);
            }
        }
    }
    if let Some(st) = event.get_mut("stacktrace") {
        f(st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn exc_event(ty: &str, value: &str, frames: Value) -> Value {
        json!({"platform": "csharp", "exception": {"values": [{"type": ty, "value": value, "stacktrace": {"frames": frames}}]}})
    }

    fn cs(module: &str, function: &str, in_app: bool) -> Value {
        json!({"module": module, "function": function, "in_app": in_app})
    }

    fn hashes(g: &Grouper, mut ev: Value) -> GroupingResult {
        g.classify(&mut ev);
        g.group(&ev)
    }

    #[test]
    fn same_stack_different_value_groups_together() {
        let g = Grouper::new();
        let frames = json!([cs("CrashLab", "Update", true), cs("Inventory", "OpenSlot", true)]);
        let a = hashes(&g, exc_event("System.InvalidOperationException", "owner 1 missing", frames.clone()));
        let b = hashes(&g, exc_event("System.InvalidOperationException", "something else", frames));
        assert_eq!(a.hashes[0], b.hashes[0]);
        assert_eq!(a.variant, "app");
    }

    #[test]
    fn different_in_app_frame_splits() {
        let g = Grouper::new();
        let a = hashes(&g, exc_event("E", "v", json!([cs("A", "Update", true), cs("B", "One", true)])));
        let b = hashes(&g, exc_event("E", "v", json!([cs("A", "Update", true), cs("B", "Two", true)])));
        assert_ne!(a.hashes[0], b.hashes[0]);
    }

    #[test]
    fn system_frames_do_not_change_app_hash() {
        let g = Grouper::new();
        let a = hashes(&g, exc_event("E", "v", json!([cs("Sys", "X", false), cs("A", "F", true)])));
        let b = hashes(&g, exc_event("E", "v", json!([cs("Sys", "Y", false), cs("A", "F", true)])));
        assert_eq!(a.hashes[0], b.hashes[0]);
        assert_ne!(a.hashes.get(1), b.hashes.get(1), "system variant differs");
    }

    #[test]
    fn no_stack_groups_by_type_and_parameterized_value() {
        let g = Grouper::new();
        let a = hashes(&g, json!({"exception": {"values": [{"type": "E", "value": "id 12 bad"}]}}));
        let b = hashes(&g, json!({"exception": {"values": [{"type": "E", "value": "id 99 bad"}]}}));
        let c = hashes(&g, json!({"exception": {"values": [{"type": "E", "value": "other"}]}}));
        assert_eq!(a.hashes[0], b.hashes[0]);
        assert_ne!(a.hashes[0], c.hashes[0]);
    }

    #[test]
    fn message_groups_by_template() {
        let g = Grouper::new();
        let a = hashes(&g, json!({"logentry": {"message": "Player 12 joined"}}));
        let b = hashes(&g, json!({"logentry": {"message": "Player 7 joined"}}));
        assert_eq!(a.hashes, b.hashes);
        assert_eq!(a.components, vec!["message:Player <int> joined"]);
    }

    #[test]
    fn recursion_is_ignored() {
        let g = Grouper::new();
        let a = hashes(&g, exc_event("E", "v", json!([cs("A", "F", true), cs("A", "Rec", true)])));
        let b = hashes(&g, exc_event("E", "v", json!([cs("A", "F", true), cs("A", "Rec", true), cs("A", "Rec", true)])));
        assert_eq!(a.hashes[0], b.hashes[0]);
    }

    #[test]
    fn custom_fingerprint() {
        let g = Grouper::new();
        let mut ev = exc_event("E", "v", json!([cs("A", "F", true)]));
        ev["fingerprint"] = json!(["my-group"]);
        let a = hashes(&g, ev.clone());
        let mut ev2 = exc_event("Other", "x", json!([cs("B", "G", true)]));
        ev2["fingerprint"] = json!(["my-group"]);
        assert_eq!(a.hashes, hashes(&g, ev2).hashes);
        assert_eq!(a.variant, "custom-fingerprint");

        let mut salted = ev.clone();
        salted["fingerprint"] = json!(["{{ default }}", "eu"]);
        let plain = hashes(&g, exc_event("E", "v", json!([cs("A", "F", true)])));
        let s = hashes(&g, salted);
        assert_ne!(s.hashes[0], plain.hashes[0]);
        let mut only_default = ev;
        only_default["fingerprint"] = json!(["{{ default }}"]);
        assert_eq!(hashes(&g, only_default).hashes, plain.hashes);
    }

    #[test]
    fn native_unity_rules_apply() {
        // Sentry marks sentry.dll frames as telemetry (-app -group) and the thread base as
        // not grouping; UnityPlayer is the engine ("framework").
        let g = Grouper::new();
        let mut ev = json!({"platform": "native", "exception": {"values": [{"type": "EXCEPTION_ACCESS_VIOLATION_READ", "stacktrace": {"frames": [
            {"function": "RtlUserThreadStart", "package": "C:\\Windows\\System32\\ntdll.dll", "in_app": false},
            {"function": "UnityMain", "package": "C:\\Game\\UnityPlayer.dll"},
            {"function": "PlayerLoop()", "package": "C:\\Game\\UnityPlayer.dll", "filename": "PlayerLoop.cpp"},
            {"function": "Foo::Crash(int)", "package": "C:\\Game\\GameNative.dll", "filename": "foo.cpp", "in_app": true},
            {"function": "sentry__crash_handler", "package": "C:\\Game\\sentry.dll"}
        ]}}]}});
        g.classify(&mut ev);
        let frames = ev.pointer("/exception/values/0/stacktrace/frames").unwrap().as_array().unwrap();
        assert_eq!(frames[0]["data"]["category"], "threadbase");
        assert_eq!(frames[1]["data"]["category"], "framework");
        assert_eq!(frames[4]["data"]["category"], "telemetry");
        assert_eq!(frames[4]["in_app"], false);
        let r = g.group(&ev);
        assert_eq!(r.variant, "app");
        assert!(r.components.iter().any(|c| c.contains("fn:Foo::Crash")), "{:?}", r.components);
        // System variant: telemetry and thread base do not contribute.
        let sys = g.variant_values(&ev, "native", false).unwrap();
        assert!(!sys.iter().any(|c| c.contains("sentry__crash_handler")), "{sys:?}");
        assert!(!sys.iter().any(|c| c.contains("RtlUserThreadStart")), "{sys:?}");
        assert!(sys.iter().any(|c| c.contains("fn:PlayerLoop")), "{sys:?}");
    }

    #[test]
    fn unity_coroutine_scheduler_frames_below_do_not_group() {
        let g = Grouper::new();
        let caller = |m: &str| json!({"module": m, "function": "Start", "in_app": false, "package": "UnityEngine.CoreModule, Version=0.0.0.0"});
        let base = json!({"module": "UnityEngine.SetupCoroutine", "function": "InvokeMoveNext", "in_app": false, "package": "UnityEngine.CoreModule, Version=0.0.0.0"});
        let top = cs("Game", "Tick", false);
        let a = g.variant_values(&exc_event("E", "v", json!([caller("X"), base.clone(), top.clone()])), "csharp", false).unwrap();
        let b = g.variant_values(&exc_event("E", "v", json!([caller("Y"), base, top])), "csharp", false).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn trims_native_signatures() {
        assert_eq!(trim_native_function("ExecutePlayerLoop(NativePlayerLoopSystem*)", "native"), "ExecutePlayerLoop");
        assert_eq!(trim_native_function("int __cdecl main(int, char**)", "native"), "main");
        assert_eq!(trim_native_function("-[BatchModePlayerApplication UpdatePlayer]", "native"), "-[BatchModePlayerApplication UpdatePlayer]");
        assert_eq!(trim_native_function("Foo::Bar", "native"), "Foo::Bar");
    }
}
