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

/// `_merge_frame`: one Symbolicator frame into an event frame.
fn merge_frame(sym: &Value) -> Value {
    let mut f = serde_json::Map::new();
    if let Some(func) = sym.get("function").and_then(Value::as_str) {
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
        if let Some(v) = sym.get(k).filter(|v| !v.is_null()) {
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
            .map(|f| f.iter().rev().map(merge_frame).collect())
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
