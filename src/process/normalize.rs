//! Event normalization: the server-side fill-in Relay and Sentry do before storing an event.
//! Defaults (level, platform, environment), timestamps, context parsing (OS and runtime from
//! `raw_description`, as in `relay-event-normalization/src/normalize/contexts.rs`), title,
//! culprit, metadata and the tags Sentry derives from contexts.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::grouping::{exception_values, message_for_grouping};

/// Event id as 32 lowercase hex chars (SDKs send it with or without dashes).
pub fn normalize_event_id(s: &str) -> Option<String> {
    let hex: String = s.chars().filter(|c| *c != '-').collect::<String>().to_lowercase();
    (hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit())).then_some(hex)
}

/// Seconds since the epoch (number) or RFC 3339 string → milliseconds.
pub fn parse_timestamp_ms(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_f64().map(|s| (s * 1000.0) as i64),
        Value::String(s) => {
            if let Ok(f) = s.parse::<f64>() {
                return Some((f * 1000.0) as i64);
            }
            let fmt = time::format_description::well_known::Rfc3339;
            let parsed = time::OffsetDateTime::parse(s, &fmt)
                .or_else(|_| time::OffsetDateTime::parse(&format!("{s}Z"), &fmt))
                .ok()?;
            Some((parsed.unix_timestamp_nanos() / 1_000_000) as i64)
        }
        _ => None,
    }
}

pub fn iso_ms(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000)
        .ok()
        .and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok())
        .unwrap_or_default()
}

static OS_WINDOWS_1: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(Microsoft\s+)?Windows\s+(NT\s+)?(?P<version>\d+\.\d+\.(?P<build>\d+)).*$").unwrap()
});
static OS_WINDOWS_2: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Windows\s+\d+\s+\((?P<version>\d+\.\d+\.(?P<build>\d+)).*$").unwrap());
static OS_MACOS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^Mac OS X (?P<version>\d+\.\d+(\.\d+)?)( \((?P<build>[a-fA-F0-9]+)\))?$").unwrap()
});
static OS_IOS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^iOS (?P<version>\d+\.\d+(\.\d+)?)").unwrap());
static OS_ANDROID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Android (OS )?(?P<version>\d+(\.\d+){0,2}) / API-(?P<api>\d+)").unwrap());
static OS_LINUX_DISTRO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^Linux (?P<kernel>\d+\.\d+(\.\d+(\.[1-9]+)?)?) (?P<name>[a-zA-Z]+) (?P<version>\d+(\.\d+){0,2})").unwrap()
});
static OS_UNAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?P<name>[a-zA-Z]+) (?P<kernel>\d+\.\d+(\.\d+(\.[1-9]+)?)?)").unwrap());
static RUNTIME_DOTNET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?P<name>.*) (?P<version>\d+\.\d+(\.\d+){0,2}).*$").unwrap());

fn set_if_missing(obj: &mut Map<String, Value>, k: &str, v: &str) {
    if !obj.get(k).is_some_and(|x| x.as_str().is_some_and(|s| !s.is_empty())) {
        obj.insert(k.into(), Value::String(v.to_string()));
    }
}

fn normalize_os(os: &mut Map<String, Value>) {
    if os.get("name").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
        return;
    }
    let Some(raw) = os.get("raw_description").and_then(Value::as_str).map(str::to_string) else {
        return;
    };
    let raw = raw.trim();
    if let Some(c) = OS_WINDOWS_1.captures(raw).or_else(|| OS_WINDOWS_2.captures(raw)) {
        set_if_missing(os, "name", "Windows");
        set_if_missing(os, "version", &c["version"]);
        set_if_missing(os, "build", &c["build"]);
    } else if let Some(c) = OS_MACOS.captures(raw) {
        set_if_missing(os, "name", "macOS");
        set_if_missing(os, "version", &c["version"]);
        if let Some(b) = c.name("build") {
            set_if_missing(os, "build", b.as_str());
        }
    } else if let Some(c) = OS_IOS.captures(raw) {
        set_if_missing(os, "name", "iOS");
        set_if_missing(os, "version", &c["version"]);
    } else if let Some(c) = OS_ANDROID.captures(raw) {
        set_if_missing(os, "name", "Android");
        set_if_missing(os, "version", &c["version"]);
    } else if let Some(c) = OS_LINUX_DISTRO.captures(raw) {
        set_if_missing(os, "name", &c["name"]);
        set_if_missing(os, "version", &c["version"]);
        set_if_missing(os, "kernel_version", &c["kernel"]);
    } else if let Some(c) = OS_UNAME.captures(raw) {
        set_if_missing(os, "name", &c["name"]);
        set_if_missing(os, "kernel_version", &c["kernel"]);
    }
}

fn normalize_runtime(rt: &mut Map<String, Value>) {
    if rt.get("name").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
        return;
    }
    let Some(raw) = rt.get("raw_description").and_then(Value::as_str).map(str::to_string) else {
        return;
    };
    if let Some(c) = RUNTIME_DOTNET.captures(&raw) {
        set_if_missing(rt, "name", &c["name"]);
        set_if_missing(rt, "version", &c["version"]);
    }
}

pub struct NormalizeInput<'a> {
    pub event_id: &'a str,
    pub received_ms: i64,
    /// Release/environment from the envelope's `trace` header, used when the event lacks them.
    pub fallback_release: Option<&'a str>,
    pub fallback_environment: Option<&'a str>,
}

/// Fills defaults and parses contexts in place. Returns the event timestamp in ms.
pub fn normalize(event: &mut Value, input: &NormalizeInput) -> i64 {
    if !event.is_object() {
        *event = json!({});
    }
    let obj = event.as_object_mut().expect("object");
    obj.insert("event_id".into(), Value::String(input.event_id.to_string()));

    // Timestamps: clamp to the receive time when the client clock is far in the future.
    let ts = obj
        .get("timestamp")
        .and_then(parse_timestamp_ms)
        .filter(|t| *t <= input.received_ms + 60_000 && *t > 0)
        .unwrap_or(input.received_ms);
    obj.insert("timestamp".into(), Value::from(ts as f64 / 1000.0));
    obj.insert("received".into(), Value::from(input.received_ms as f64 / 1000.0));

    if !obj.get("platform").is_some_and(Value::is_string) {
        obj.insert("platform".into(), Value::from("other"));
    }
    let level = obj.get("level").and_then(Value::as_str).unwrap_or("error").to_lowercase();
    let level = match level.as_str() {
        "fatal" | "error" | "warning" | "info" | "debug" => level,
        "warn" => "warning".into(),
        "critical" => "fatal".into(),
        "log" => "info".into(),
        _ => "error".into(),
    };
    obj.insert("level".into(), Value::String(level));
    if !obj.get("environment").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
        let env = input.fallback_environment.unwrap_or("production");
        obj.insert("environment".into(), Value::from(env));
    }
    match obj.get("release").and_then(Value::as_str).map(str::trim) {
        Some(r) if !r.is_empty() => {
            let r = r.to_string();
            obj.insert("release".into(), Value::String(r));
        }
        _ => {
            obj.remove("release");
            if let Some(r) = input.fallback_release {
                obj.insert("release".into(), Value::from(r));
            }
        }
    }

    // `tags` may be an object or a list of pairs.
    if let Some(Value::Array(pairs)) = obj.get("tags") {
        let mut m = Map::new();
        for p in pairs {
            if let Some([k, v]) = p.as_array().map(Vec::as_slice)
                && let (Some(k), Some(v)) = (k.as_str(), value_to_tag(v))
            {
                m.insert(k.to_string(), Value::String(v));
            }
        }
        obj.insert("tags".into(), Value::Object(m));
    }

    if let Some(ctx) = obj.get_mut("contexts").and_then(Value::as_object_mut) {
        if let Some(os) = ctx.get_mut("os").and_then(Value::as_object_mut) {
            normalize_os(os);
        }
        if let Some(os) = ctx.get_mut("client_os").and_then(Value::as_object_mut) {
            normalize_os(os);
        }
        if let Some(rt) = ctx.get_mut("runtime").and_then(Value::as_object_mut) {
            normalize_runtime(rt);
        }
    }

    let ty = if !exception_values(event).is_empty() { "error" } else { "default" };
    event["type"] = Value::from(ty);
    ts
}

fn value_to_tag(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Title, culprit and metadata, as in Sentry's `ErrorEvent`/`DefaultEvent` (`eventtypes`).
#[derive(Debug, Clone, PartialEq)]
pub struct EventSummary {
    pub title: String,
    pub culprit: Option<String>,
    pub metadata: Value,
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(3)).collect();
        t.push_str("...");
        t
    }
}

fn is_native_platform(p: &str) -> bool {
    matches!(p, "objc" | "cocoa" | "swift" | "native" | "c")
}

/// The frame Sentry reports as the culprit: the innermost in-app frame, else the innermost one.
fn culprit_frame(frames: &[Value]) -> Option<&Value> {
    let named = |f: &&Value| f.get("function").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    frames
        .iter()
        .rev()
        .find(|f| f.get("in_app").and_then(Value::as_bool) == Some(true) && named(f))
        .or_else(|| frames.iter().rev().find(named))
        .or_else(|| frames.last())
}

fn frame_culprit(f: &Value, platform: &str) -> Option<String> {
    let s = |k: &str| f.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let p = s("platform").unwrap_or(platform);
    if is_native_platform(p) {
        let func = s("function").or(s("symbol"))?;
        return Some(match s("filename") {
            Some(file) => format!("{func} ({file})"),
            None => func.to_string(),
        });
    }
    let func = s("function");
    let module = s("module").or(s("filename"));
    match (module, func) {
        (Some(m), Some(f)) => Some(format!("{m} in {f}")),
        (Some(m), None) => Some(m.to_string()),
        (None, Some(f)) => Some(f.to_string()),
        _ => None,
    }
}

pub fn summarize(event: &Value) -> EventSummary {
    let mut s = summarize_default(event);
    // A server fingerprint rule with `title="…"` names the issue (Sentry's
    // _apply_custom_title_if_needed, src/sentry/grouping/api.py).
    if let Some(t) = event.pointer("/_fingerprint_info/matched_rule/attributes/title").and_then(Value::as_str) {
        s.title = truncate(&crate::grouping::fingerprinting::expand_title(t, event), 200);
    }
    s
}

fn summarize_default(event: &Value) -> EventSummary {
    let platform = event.get("platform").and_then(Value::as_str).unwrap_or("other");
    let excs = exception_values(event);
    if let Some(exc) = excs.last() {
        let ty = exc.get("type").and_then(Value::as_str).unwrap_or("Error");
        let value = exc.get("value").and_then(Value::as_str).map(|v| v.lines().next().unwrap_or("").trim().to_string());
        let title = match &value {
            Some(v) if !v.is_empty() => truncate(&format!("{ty}: {v}"), 200),
            _ => ty.to_string(),
        };
        let frames = exc.pointer("/stacktrace/frames").and_then(Value::as_array);
        let cf = frames.and_then(|f| culprit_frame(f));
        let culprit = event
            .get("transaction")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| cf.and_then(|f| frame_culprit(f, platform)));
        let mut metadata = json!({ "type": ty });
        if let Some(v) = &value {
            metadata["value"] = Value::from(truncate(v, 200));
        }
        if let Some(f) = cf {
            for k in ["filename", "function", "module"] {
                if let Some(v) = f.get(k).filter(|v| v.is_string()) {
                    metadata[k] = v.clone();
                }
            }
        }
        if let Some(m) = exc.pointer("/mechanism/type") {
            metadata["mechanism"] = m.clone();
        }
        return EventSummary {
            title,
            culprit: culprit.map(|c| truncate(&c, 200)),
            metadata,
        };
    }
    let message = event
        .pointer("/logentry/formatted")
        .or_else(|| event.pointer("/logentry/message"))
        .or_else(|| event.get("message").filter(|m| m.is_string()))
        .and_then(Value::as_str)
        .map(|m| m.lines().next().unwrap_or("").trim().to_string())
        .filter(|m| !m.is_empty())
        .or_else(|| message_for_grouping(event));
    let title = truncate(message.as_deref().unwrap_or("<unlabeled event>"), 200);
    let frames = event
        .pointer("/threads/values/0/stacktrace/frames")
        .or_else(|| event.pointer("/stacktrace/frames"))
        .and_then(Value::as_array);
    let culprit = event
        .get("transaction")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| frames.and_then(|f| culprit_frame(f)).and_then(|f| frame_culprit(f, platform)));
    EventSummary {
        title: title.clone(),
        culprit,
        metadata: json!({ "title": title }),
    }
}

/// A stable key for "users affected": the user id, else email, username or IP.
pub fn user_key(event: &Value) -> Option<String> {
    let u = event.get("user")?;
    for (k, prefix) in [("id", "id"), ("email", "email"), ("username", "username"), ("ip_address", "ip")] {
        if let Some(v) = u.get(k).and_then(value_to_tag).filter(|s| !s.is_empty() && s != "{{auto}}") {
            return Some(format!("{prefix}:{v}"));
        }
    }
    None
}

/// Whether the event is a crash: the process died (minidump, native signal) or the level is fatal.
pub fn is_crash(event: &Value) -> bool {
    if event.get("level").and_then(Value::as_str) == Some("fatal") {
        return true;
    }
    exception_values(event).iter().any(|e| {
        let mech = e.pointer("/mechanism/type").and_then(Value::as_str).unwrap_or("");
        let handled = e.pointer("/mechanism/handled").and_then(Value::as_bool);
        // An app hang (`AppHang`, handled) is an error, not a crash: the process lived on.
        matches!(mech, "minidump" | "signalhandler" | "UnhandledExceptionFilter" | "mach")
            || (handled == Some(false) && e.pointer("/mechanism/meta/signal").is_some())
    })
}

/// Tags Sentry derives automatically, plus the event's own tags. Values are capped at 200 chars.
pub fn derive_tags(event: &Value) -> Vec<(String, String)> {
    let mut tags: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: Option<String>| {
        if let Some(v) = v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
            if !tags.iter().any(|(kk, _)| kk == k) {
                tags.push((k.to_string(), truncate(&v, 200)));
            }
        }
    };
    let s = |p: &str| event.pointer(p).and_then(value_to_tag);
    put("level", s("/level"));
    put("environment", s("/environment"));
    put("release", s("/release"));
    put("dist", s("/dist"));
    put("logger", s("/logger"));
    put("server_name", s("/server_name"));
    put("transaction", s("/transaction"));
    if let Some(exc) = exception_values(event).last() {
        if let Some(h) = exc.pointer("/mechanism/handled").and_then(Value::as_bool) {
            put("handled", Some(if h { "yes" } else { "no" }.into()));
        }
        put("mechanism", exc.pointer("/mechanism/type").and_then(value_to_tag));
    }
    put("user", user_key(event));
    let os_name = s("/contexts/os/name");
    put("os.name", os_name.clone());
    put(
        "os",
        os_name.map(|n| match s("/contexts/os/version") {
            Some(v) => format!("{n} {v}"),
            None => n,
        }),
    );
    put("device", s("/contexts/device/model"));
    put("device.family", s("/contexts/device/family"));
    let rt = s("/contexts/runtime/name");
    put("runtime.name", rt.clone());
    put(
        "runtime",
        rt.map(|n| match s("/contexts/runtime/version") {
            Some(v) => format!("{n} {v}"),
            None => n,
        }),
    );
    put("gpu.name", s("/contexts/gpu/name"));
    put("gpu.vendor", s("/contexts/gpu/vendor_name"));
    put("unity.version", s("/contexts/unity/editor_version"));
    if let Some(m) = event.get("tags").and_then(Value::as_object) {
        for (k, v) in m {
            put(k, value_to_tag(v));
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_contexts() {
        let mut os = json!({"raw_description": "Windows 10  (10.0.19043) 64bit"});
        normalize_os(os.as_object_mut().unwrap());
        assert_eq!(os["name"], "Windows");
        assert_eq!(os["version"], "10.0.19043");
        assert_eq!(os["build"], "19043");
        let mut os = json!({"raw_description": "Mac OS X 27.0.1"});
        normalize_os(os.as_object_mut().unwrap());
        assert_eq!(os["name"], "macOS");
        assert_eq!(os["version"], "27.0.1");
        let mut os = json!({"raw_description": "Microsoft Windows NT 10.0.22631.0"});
        normalize_os(os.as_object_mut().unwrap());
        assert_eq!(os["version"], "10.0.22631");
    }

    #[test]
    fn runtime_context() {
        let mut rt = json!({"raw_description": "Mono 6.13.0 (explicit/dc7ab1aa)"});
        normalize_runtime(rt.as_object_mut().unwrap());
        assert_eq!(rt["name"], "Mono");
        assert_eq!(rt["version"], "6.13.0");
    }

    #[test]
    fn timestamps() {
        assert_eq!(parse_timestamp_ms(&json!(1.5)), Some(1500));
        assert_eq!(parse_timestamp_ms(&json!("2026-11-28T02:09:10.583088+00:00")), Some(1795831750583));
        assert_eq!(parse_timestamp_ms(&json!("2026-11-28T02:09:10")), Some(1795831750000));
        assert_eq!(normalize_event_id("9bb8819c-0ba9-4e38-32a8-c59ca930ab19").unwrap(), "9bb8819c0ba94e3832a8c59ca930ab19");
        assert!(normalize_event_id("nope").is_none());
    }

    #[test]
    fn defaults_and_future_clamp() {
        let mut ev = json!({"timestamp": 9999999999.0, "level": "warn", "tags": [["a", "1"], ["b", 2]]});
        let ts = normalize(&mut ev, &NormalizeInput { event_id: "e", received_ms: 1000_000, fallback_release: Some("r@1"), fallback_environment: None });
        assert_eq!(ts, 1000_000);
        assert_eq!(ev["level"], "warning");
        assert_eq!(ev["environment"], "production");
        assert_eq!(ev["release"], "r@1");
        assert_eq!(ev["platform"], "other");
        assert_eq!(ev["type"], "default");
        assert_eq!(ev["tags"], json!({"a": "1", "b": "2"}));
    }

    #[test]
    fn titles() {
        let ev = json!({"platform": "csharp", "exception": {"values": [{"type": "System.InvalidOperationException", "value": "Inventory owner is missing",
            "stacktrace": {"frames": [{"module": "CrashLab", "function": "Update", "in_app": true}, {"module": "Inventory", "function": "CountItems", "in_app": true}, {"module": "System.X", "function": "Y", "in_app": false}]}}]}});
        let s = summarize(&ev);
        assert_eq!(s.title, "System.InvalidOperationException: Inventory owner is missing");
        assert_eq!(s.culprit.as_deref(), Some("Inventory in CountItems"));
        assert_eq!(s.metadata["function"], "CountItems");
        let ev = json!({"logentry": {"message": "crashlab: the door controller lost its target"}});
        assert_eq!(summarize(&ev).title, "crashlab: the door controller lost its target");
        let ev = json!({"platform": "native", "exception": {"values": [{"type": "EXCEPTION_ACCESS_VIOLATION_WRITE", "value": "Fatal Error: EXCEPTION_ACCESS_VIOLATION_WRITE",
            "stacktrace": {"frames": [{"function": "PlayerLoop", "filename": "PlayerLoop.cpp"}]}}]}});
        let s = summarize(&ev);
        assert_eq!(s.culprit.as_deref(), Some("PlayerLoop (PlayerLoop.cpp)"));
    }

    #[test]
    fn crashes_and_hangs() {
        let hang = json!({"level": "error", "exception": {"values": [{"type": "AppHang", "mechanism": {"type": "AppHang", "handled": true, "synthetic": true}}]}});
        assert!(!is_crash(&hang));
        let dump = json!({"level": "error", "exception": {"values": [{"mechanism": {"type": "minidump", "handled": false}}]}});
        assert!(is_crash(&dump));
        assert!(is_crash(&json!({"level": "fatal"})));
        let unity = json!({"exception": {"values": [{"mechanism": {"type": "Unity.LogException", "handled": false}}]}});
        assert!(!is_crash(&unity), "an unhandled C# exception does not end a Unity game");
    }

    #[test]
    fn tags_from_contexts() {
        let mut ev = json!({"level": "error", "environment": "playtest", "release": "game@1.2", "user": {"id": "abc"},
            "contexts": {"os": {"raw_description": "Windows 10  (10.0.19043) 64bit"}, "runtime": {"name": "Mono", "version": "6.13.0"},
                         "gpu": {"name": "NVIDIA GeForce GTX 470", "vendor_name": "NVIDIA"}, "device": {"model": "Mac15,3"}},
            "exception": {"values": [{"type": "E", "mechanism": {"type": "Unity.LogException", "handled": false}}]},
            "tags": {"crashlab.action": "exception"}});
        normalize(&mut ev, &NormalizeInput { event_id: "e", received_ms: 1, fallback_release: None, fallback_environment: None });
        let tags = derive_tags(&ev);
        let get = |k: &str| tags.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.as_str());
        assert_eq!(get("os"), Some("Windows 10.0.19043"));
        assert_eq!(get("os.name"), Some("Windows"));
        assert_eq!(get("runtime"), Some("Mono 6.13.0"));
        assert_eq!(get("handled"), Some("no"));
        assert_eq!(get("mechanism"), Some("Unity.LogException"));
        assert_eq!(get("user"), Some("id:abc"));
        assert_eq!(get("gpu.name"), Some("NVIDIA GeForce GTX 470"));
        assert_eq!(get("crashlab.action"), Some("exception"));
        assert_eq!(get("device"), Some("Mac15,3"));
    }
}
