//! Native crash processing with Symbolicator.
//!
//! The minidump goes to a Symbolicator container (`POST /minidump`) together with the symbol
//! sources: flightbox's own debug file store (a `filesystem` source in Symbolicator's unified
//! layout), Microsoft's and Unity's public symbol servers. The response is merged into the event
//! the way Sentry does it (`src/sentry/lang/native/processing.py`, `_merge_full_response`): crash
//! reason → exception, requesting thread → exception stack trace, other threads, modules →
//! `debug_meta.images`, system info → OS/device contexts.

use std::time::Duration;

use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub struct SymbolicatorConfig {
    /// e.g. `http://127.0.0.1:3021`
    pub url: String,
    /// Path of the debug file store as Symbolicator sees it (inside its container).
    pub store_path: String,
    /// Also query Microsoft's and Unity's public symbol servers.
    pub public_sources: bool,
    pub timeout: Duration,
}

pub fn sources(cfg: &SymbolicatorConfig) -> Value {
    let mut s = vec![json!({
        "id": "flightbox",
        "type": "filesystem",
        "path": cfg.store_path,
        "layout": {"type": "unified"},
        "is_public": false
    })];
    if cfg.public_sources {
        // Same public sources Sentry offers as built-in repositories (`sentry/conf/server.py`,
        // SENTRY_BUILTIN_SOURCES "microsoft" and "unity").
        s.push(json!({
            "id": "microsoft",
            "type": "http",
            "url": "https://msdl.microsoft.com/download/symbols/",
            "layout": {"type": "symstore"},
            "filters": {"filetypes": ["pe", "pdb", "portablepdb"]},
            "is_public": true
        }));
        s.push(json!({
            "id": "unity",
            "type": "http",
            "url": "http://symbolserver.unity3d.com/",
            "layout": {"type": "symstore"},
            "filters": {"filetypes": ["pe", "pdb"]},
            "is_public": true
        }));
    }
    Value::Array(s)
}

/// Sends a minidump to Symbolicator and waits for the result.
pub async fn symbolicate_minidump(
    client: &reqwest::Client,
    cfg: &SymbolicatorConfig,
    minidump: Vec<u8>,
) -> anyhow::Result<Value> {
    let form = reqwest::multipart::Form::new()
        .part("upload_file_minidump", reqwest::multipart::Part::bytes(minidump).file_name("minidump.dmp"))
        .text("sources", sources(cfg).to_string())
        .text("platform", "\"native\"");
    let url = format!("{}/minidump?timeout={}", cfg.url.trim_end_matches('/'), cfg.timeout.as_secs());
    let mut resp: Value = client
        .post(&url)
        .multipart(form)
        .timeout(cfg.timeout + Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    // A long symbolication answers `pending`; poll the request until it completes.
    let deadline = tokio::time::Instant::now() + cfg.timeout * 4;
    while resp.get("status").and_then(Value::as_str) == Some("pending") {
        if tokio::time::Instant::now() > deadline {
            anyhow::bail!("symbolicator did not finish in time");
        }
        let id = resp
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("pending response without request_id"))?
            .to_string();
        resp = client
            .get(format!("{}/requests/{id}?timeout=30", cfg.url.trim_end_matches('/')))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
    }
    Ok(resp)
}

/// Sentry's NATIVE_PLATFORMS (src/sentry/lang/native/utils.py): `csharp` is among them, since
/// IL2CPP builds send C# exceptions whose frames carry native addresses in GameAssembly.
fn is_native_platform(p: &str) -> bool {
    matches!(p, "objc" | "cocoa" | "swift" | "native" | "c" | "csharp")
}

/// Sentry's `_handles_frame`: a native frame with an address that was not symbolicated yet.
fn handles_frame(event_platform: &str, f: &Value) -> bool {
    if f.pointer("/data/symbolicator_status").is_some() {
        return false;
    }
    let p = f.get("platform").and_then(Value::as_str).unwrap_or(event_platform);
    // A Mono frame (method token + IL offset into a Portable PDB) is resolved by
    // `managed::symbolicate_managed`, not as a native address.
    if p == "csharp" && f.get("function_id").is_some() {
        return false;
    }
    is_native_platform(p) && f.get("instruction_addr").is_some_and(|a| !a.is_null())
}

/// Native stack traces carried in the event itself (sentry-native's own stack walk, IL2CPP…)
/// go to Symbolicator's `/symbolicate`, as Sentry does before minidump processing
/// (`_process_native_event_stacktraces` in `lang/native/processing.py`). Returns whether a
/// request was made.
pub async fn symbolicate_event_stacktraces(client: &reqwest::Client, cfg: &SymbolicatorConfig, event: &mut Value) -> anyhow::Result<bool> {
    let platform = event.get("platform").and_then(Value::as_str).unwrap_or("native").to_string();
    let modules: Vec<Value> = event
        .pointer("/debug_meta/images")
        .and_then(Value::as_array)
        .map(|imgs| {
            imgs.iter()
                .filter(|i| matches!(i.get("type").and_then(Value::as_str), Some("apple" | "symbolic" | "elf" | "macho" | "pe" | "wasm")))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let module_index_by_debug_id: std::collections::HashMap<String, usize> = modules
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.get("debug_id").and_then(Value::as_str).map(|d| (d.to_lowercase(), i)))
        .collect();

    // Collect the stack traces with native frames, remembering where they live.
    let mut pointers: Vec<String> = Vec::new();
    let mut requests: Vec<Value> = Vec::new();
    let mut candidates: Vec<String> = Vec::new();
    if let Some(n) = event.pointer("/exception/values").and_then(Value::as_array).map(Vec::len) {
        candidates.extend((0..n).map(|i| format!("/exception/values/{i}/stacktrace")));
    }
    if let Some(n) = event.pointer("/threads/values").and_then(Value::as_array).map(Vec::len) {
        candidates.extend((0..n).map(|i| format!("/threads/values/{i}/stacktrace")));
    }
    candidates.push("/stacktrace".into());
    for ptr in candidates {
        let Some(st) = event.pointer(&ptr) else { continue };
        let frames = st.get("frames").and_then(Value::as_array).cloned().unwrap_or_default();
        let sym_frames: Vec<Value> = frames
            .iter()
            .rev()
            .filter(|f| handles_frame(&platform, f))
            .map(|f| {
                let mut sf = f.clone();
                let mode = sf.as_object_mut().and_then(|o| o.remove("addr_mode"));
                if let Some(Value::String(m)) = mode
                    && let Some(arg) = m.strip_prefix("rel:")
                {
                    let idx = module_index_by_debug_id.get(&arg.to_lowercase()).copied().or_else(|| arg.parse().ok());
                    if let Some(i) = idx {
                        sf["addr_mode"] = json!(format!("rel:{i}"));
                    }
                }
                sf
            })
            .collect();
        if sym_frames.is_empty() {
            continue;
        }
        pointers.push(ptr);
        requests.push(json!({"registers": st.get("registers").cloned().unwrap_or(json!({})), "frames": sym_frames}));
    }
    if requests.is_empty() {
        return Ok(false);
    }
    let signal = event.pointer("/exception/values/0/mechanism/meta/signal/number").and_then(Value::as_i64);
    let mut body = json!({
        "platform": platform,
        "sources": sources(cfg),
        "options": {"dif_candidates": false, "apply_source_context": true, "frame_order": "callee_first"},
        "stacktraces": requests,
        "modules": modules,
    });
    if let Some(s) = signal {
        body["signal"] = json!(s);
    }
    let url = format!("{}/symbolicate?timeout={}", cfg.url.trim_end_matches('/'), cfg.timeout.as_secs());
    let mut resp: Value = client.post(&url).json(&body).timeout(cfg.timeout + Duration::from_secs(30)).send().await?.error_for_status()?.json().await?;
    let deadline = tokio::time::Instant::now() + cfg.timeout * 4;
    while resp.get("status").and_then(Value::as_str) == Some("pending") {
        anyhow::ensure!(tokio::time::Instant::now() < deadline, "symbolicator did not finish in time");
        let id = resp.get("request_id").and_then(Value::as_str).unwrap_or_default().to_string();
        resp = client.get(format!("{}/requests/{id}?timeout=30", cfg.url.trim_end_matches('/'))).send().await?.error_for_status()?.json().await?;
    }
    anyhow::ensure!(resp.get("status").and_then(Value::as_str) == Some("completed"), "symbolication failed: {}", resp.get("message").and_then(Value::as_str).unwrap_or(""));

    // Modules: Symbolicator knows more (status, names).
    if let Some(done) = resp.get("modules").and_then(Value::as_array)
        && let Some(imgs) = event.pointer_mut("/debug_meta/images").and_then(Value::as_array_mut)
    {
        let mut k = 0;
        for img in imgs.iter_mut() {
            if !matches!(img.get("type").and_then(Value::as_str), Some("apple" | "symbolic" | "elf" | "macho" | "pe" | "wasm")) {
                continue;
            }
            if let (Some(o), Some(c)) = (img.as_object_mut(), done.get(k).and_then(Value::as_object)) {
                for (key, v) in c {
                    if !(v.is_null() || (v == "unknown" && (key == "arch" || key == "type"))) {
                        o.insert(key.clone(), v.clone());
                    }
                }
            }
            k += 1;
        }
    }
    let done_stacks = resp.get("stacktraces").and_then(Value::as_array).cloned().unwrap_or_default();
    for (ptr, done) in pointers.iter().zip(done_stacks) {
        let mut by_idx: std::collections::BTreeMap<i64, Vec<Value>> = Default::default();
        for f in done.get("frames").and_then(Value::as_array).into_iter().flatten() {
            by_idx.entry(f.get("original_index").and_then(Value::as_i64).unwrap_or(-1)).or_default().push(f.clone());
        }
        let st = event.pointer_mut(ptr).expect("pointer collected above");
        let raw: Vec<Value> = st.get("frames").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut new_frames = Vec::new();
        let mut native_idx = 0i64;
        for raw_frame in raw.iter().rev() {
            if !handles_frame(&platform, raw_frame) {
                new_frames.push(raw_frame.clone());
                continue;
            }
            for c in by_idx.get(&native_idx).into_iter().flatten() {
                let mut merged = raw_frame.clone();
                if let (Some(m), Value::Object(add)) = (merged.as_object_mut(), merge_frame(c, &platform)) {
                    for (k, v) in add {
                        m.insert(k, v);
                    }
                    if c.get("addr_mode").is_none() {
                        m.remove("addr_mode");
                    }
                }
                new_frames.push(merged);
            }
            native_idx += 1;
        }
        new_frames.reverse();
        st["frames"] = Value::Array(new_frames);
    }
    Ok(true)
}

/// Relay's native placeholder (`relay-server/src/utils/native.rs`, `write_native_placeholder`):
/// marks the event as a minidump crash and stands in if processing fails.
pub fn write_minidump_placeholder(event: &mut Value) {
    event["platform"] = json!("native");
    if event.get("level").is_none_or(Value::is_null) {
        event["level"] = json!("fatal");
    }
    let values = event
        .pointer_mut("/exception/values")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    let handled = values
        .last()
        .and_then(|e| e.pointer("/mechanism/handled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut placeholder = json!({
        "type": "Minidump",
        "value": "Invalid Minidump",
        "mechanism": {"type": "minidump", "handled": handled, "synthetic": true}
    });
    if let Some(last) = values.last() {
        for k in ["thread_id", "stacktrace"] {
            if let Some(v) = last.get(k) {
                placeholder[k] = v.clone();
            }
        }
    }
    let mut all = vec![placeholder];
    all.extend(values);
    event["exception"] = json!({ "values": all });
}

fn trim(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// `_merge_frame`: one Symbolicator frame into an event frame. For `csharp` (IL2CPP) events the
/// SDK's C# function and package names stay: Symbolicator only knows the C++ ones.
fn merge_frame(sym: &Value, platform: &str) -> Value {
    let mut f = serde_json::Map::new();
    let csharp = platform == "csharp";
    if !csharp && let Some(func) = sym.get("function").and_then(Value::as_str) {
        f.insert("function".into(), json!(trim(func, 256)));
    }
    for k in [
        "instruction_addr",
        "function_id",
        "symbol",
        "abs_path",
        "filename",
        "lineno",
        "colno",
        "package",
        "trust",
        "pre_context",
        "context_line",
        "post_context",
        "source_link",
        "addr_mode",
        "sym_addr",
    ] {
        if csharp && k == "package" {
            continue;
        }
        // Sentry copies only truthy values (`if symbolicated.get(k)`): no `lineno: 0`.
        if let Some(v) = sym.get(k).filter(|v| match v {
            Value::Null => false,
            Value::String(s) => !s.is_empty(),
            Value::Number(n) => n.as_f64() != Some(0.0),
            Value::Array(a) => !a.is_empty(),
            _ => true,
        }) {
            f.insert(k.into(), v.clone());
        }
    }
    if !f.contains_key("filename")
        && let Some(p) = sym.get("abs_path").and_then(Value::as_str)
    {
        f.insert("filename".into(), json!(p.rsplit(['/', '\\']).next().unwrap_or(p)));
    }
    if let Some(st) = sym.get("status").and_then(Value::as_str) {
        f.insert("data".into(), json!({"symbolicator_status": st}));
    }
    Value::Object(f)
}

/// `_merge_full_response`: a Symbolicator minidump response into the event.
pub fn merge_minidump_response(event: &mut Value, resp: &Value) -> anyhow::Result<()> {
    match resp.get("status").and_then(Value::as_str) {
        Some("completed") => {}
        other => anyhow::bail!(
            "symbolication {}: {}",
            other.unwrap_or("failed"),
            resp.get("message").and_then(Value::as_str).unwrap_or("")
        ),
    }
    event["platform"] = json!("native");
    if let Some(si) = resp.get("system_info").filter(|v| v.is_object()) {
        let ctx = event
            .as_object_mut()
            .expect("event object")
            .entry("contexts")
            .or_insert_with(|| json!({}));
        let os = ctx.as_object_mut().expect("contexts object").entry("os").or_insert_with(|| json!({}));
        os["type"] = json!("os");
        let set_default = |o: &mut Value, k: &str, v: Option<&Value>| {
            if let Some(v) = v.filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                && o.get(k).is_none_or(Value::is_null)
            {
                o[k] = v.clone();
            }
        };
        let (name, ver, build) = (si.get("os_name"), si.get("os_version"), si.get("os_build"));
        set_default(os, "version", ver);
        set_default(os, "build", build);
        let has_vb = ver.and_then(Value::as_str).is_some_and(|s| !s.is_empty())
            || build.and_then(Value::as_str).is_some_and(|s| !s.is_empty());
        if has_vb {
            set_default(os, "name", name);
        } else {
            set_default(os, "raw_description", name);
        }
        let dev = ctx.as_object_mut().expect("contexts object").entry("device").or_insert_with(|| json!({}));
        dev["type"] = json!("device");
        set_default(dev, "arch", si.get("cpu_arch"));
        set_default(dev, "model", si.get("device_model"));
    }

    let images: Vec<Value> = resp
        .get("modules")
        .and_then(Value::as_array)
        .map(|mods| {
            mods.iter()
                .map(|m| {
                    let mut img = serde_json::Map::new();
                    if let Some(o) = m.as_object() {
                        for (k, v) in o {
                            if !(v.is_null() || (v == "unknown" && (k == "arch" || k == "type"))) {
                                img.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    Value::Object(img)
                })
                .collect()
        })
        .unwrap_or_default();
    event["debug_meta"] = json!({ "images": images });

    if event.pointer("/exception/values/0").is_none() {
        write_minidump_placeholder(event);
    }
    let crashed = resp.get("crashed").and_then(Value::as_bool).unwrap_or(false);
    {
        let exc = event.pointer_mut("/exception/values/0").expect("placeholder exception");
        let reason = resp.get("crash_reason").and_then(Value::as_str).filter(|s| !s.is_empty());
        if let Some(a) = resp.get("assertion").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            exc["value"] = json!(format!("Assertion Error: {a}"));
        } else if let Some(d) = resp.get("crash_details").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            exc["value"] = json!(d);
        } else if let Some(r) = reason {
            exc["value"] = json!(format!("Fatal Error: {r}"));
        } else if let Some(o) = exc.as_object_mut() {
            o.remove("value");
        }
        if let Some(r) = reason {
            exc["type"] = json!(r);
        }
    }

    let mut threads = Vec::new();
    for st in resp.get("stacktraces").and_then(Value::as_array).into_iter().flatten() {
        let requesting = st.get("is_requesting").and_then(Value::as_bool).unwrap_or(false);
        let tid = st.get("thread_id").cloned().unwrap_or(Value::Null);
        let mut thread = json!({ "id": tid });
        if let Some(n) = st.get("thread_name").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            thread["name"] = json!(n);
        }
        // Symbolicator lists the crashing frame first; Sentry stores frames caller-first.
        let frames: Vec<Value> = st
            .get("frames")
            .and_then(Value::as_array)
            .map(|f| f.iter().rev().map(|x| merge_frame(x, "native")).collect())
            .unwrap_or_default();
        let mut stacktrace = json!({ "frames": frames });
        if let Some(r) = st.get("registers").filter(|r| r.is_object()) {
            stacktrace["registers"] = r.clone();
        }
        if requesting {
            if crashed {
                thread["crashed"] = json!(true);
            } else {
                thread["current"] = json!(true);
            }
            let exc = event.pointer_mut("/exception/values/0").expect("placeholder exception");
            exc["thread_id"] = tid;
            exc["stacktrace"] = stacktrace;
        } else {
            thread["stacktrace"] = stacktrace;
        }
        threads.push(thread);
    }
    if !threads.is_empty() {
        event["threads"] = json!({ "values": threads });
    }
    if event.get("level").is_none_or(Value::is_null) {
        event["level"] = json!(if crashed { "fatal" } else { "info" });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IL2CPP: the SDK sends C# frames with native addresses in GameAssembly; Mono frames carry a
    /// method token and stay with the Portable PDB path. Symbolicator's C++ names do not replace
    /// the SDK's C# ones.
    #[test]
    fn il2cpp_frames_are_native_mono_frames_are_not() {
        let il2cpp = json!({"function": "Inventory.CountItems", "package": "Assembly-CSharp", "instruction_addr": "0x1040004fc", "in_app": true});
        let mono = json!({"function": "Inventory.CountItems", "function_id": "0xe", "instruction_addr": "0x12", "addr_mode": "rel:3"});
        assert!(handles_frame("csharp", &il2cpp));
        assert!(!handles_frame("csharp", &mono));
        assert!(!handles_frame("csharp", &json!({"function": "Update"})));
        let sym = json!({"function": "Inventory_CountItems_mF1A2", "package": "/App/GameAssembly.dylib", "abs_path": "/game/Assets/Scripts/Inventory.cs", "lineno": 37, "status": "symbolicated"});
        let m = merge_frame(&sym, "csharp");
        assert!(m.get("function").is_none() && m.get("package").is_none());
        assert_eq!((m["filename"].clone(), m["lineno"].clone()), (json!("Inventory.cs"), json!(37)));
        assert_eq!(merge_frame(&sym, "native")["function"], "Inventory_CountItems_mF1A2");
    }

    #[test]
    fn merges_response_like_sentry() {
        let mut ev = json!({"level": "fatal", "contexts": {"os": {"name": "Windows"}}});
        write_minidump_placeholder(&mut ev);
        assert_eq!(ev["exception"]["values"][0]["mechanism"]["type"], "minidump");
        let resp = json!({
            "status": "completed", "crashed": true, "crash_reason": "EXCEPTION_ACCESS_VIOLATION_WRITE",
            "system_info": {"os_name": "Windows", "os_version": "10.0.19043", "os_build": "", "cpu_arch": "x86_64"},
            "modules": [{"type": "pe", "code_file": "C:\\g\\UnityPlayer.dll", "debug_status": "found", "arch": "unknown", "image_addr": "0x7ff6"}],
            "stacktraces": [
                {"thread_id": 1, "is_requesting": true, "frames": [
                    {"function": "Crash", "instruction_addr": "0x10", "package": "C:\\g\\UnityPlayer.dll", "abs_path": "D:\\src\\Crash.cpp", "lineno": 5, "trust": "context", "status": "symbolicated"},
                    {"function": "UnityMain", "instruction_addr": "0x20", "package": "C:\\g\\UnityPlayer.dll", "trust": "cfi", "status": "symbolicated"}]},
                {"thread_id": 2, "thread_name": "Worker", "frames": [{"instruction_addr": "0x30", "status": "missing"}]}
            ]
        });
        merge_minidump_response(&mut ev, &resp).unwrap();
        let exc = &ev["exception"]["values"][0];
        assert_eq!(exc["type"], "EXCEPTION_ACCESS_VIOLATION_WRITE");
        assert_eq!(exc["value"], "Fatal Error: EXCEPTION_ACCESS_VIOLATION_WRITE");
        let frames = exc["stacktrace"]["frames"].as_array().unwrap();
        assert_eq!(frames[0]["function"], "UnityMain", "caller first");
        assert_eq!(frames[1]["filename"], "Crash.cpp");
        assert_eq!(ev["threads"]["values"][0]["crashed"], true);
        assert_eq!(ev["threads"]["values"][1]["name"], "Worker");
        assert!(ev["threads"]["values"][0].get("stacktrace").is_none(), "crashing stack lives on the exception");
        assert_eq!(ev["contexts"]["os"]["version"], "10.0.19043");
        assert_eq!(ev["contexts"]["device"]["arch"], "x86_64");
        assert!(ev["debug_meta"]["images"][0].get("arch").is_none());
        assert_eq!(ev["platform"], "native");
    }

    #[test]
    fn failed_response_is_an_error() {
        let mut ev = json!({});
        assert!(merge_minidump_response(&mut ev, &json!({"status": "failed", "message": "bad"})).is_err());
    }
}
