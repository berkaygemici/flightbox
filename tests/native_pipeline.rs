//! A Windows native crash end to end: crashpad's multipart upload (with sentry-native's real
//! msgpack event and breadcrumbs from the crashlab Windows player) → `/minidump/` → worker →
//! Symbolicator → issue. Symbolicator is stood in by a server answering with a response the real
//! Symbolicator gave for that crash's minidump (`symbolicator-minidump-windows.json`).

mod common;

use axum::Json;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::{FIXTURES, TestApp};
use serde_json::Value;

async fn fake_symbolicator() -> String {
    let resp: Value = serde_json::from_slice(&std::fs::read(format!("{FIXTURES}/symbolicator-minidump-windows.json")).unwrap()).unwrap();
    let app = axum::Router::new().route("/minidump", axum::routing::post(move || async move { Json(resp) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn multipart(parts: &[(&str, &str, Vec<u8>)]) -> (String, Vec<u8>) {
    let boundary = "------------------------flightboxtest";
    let mut body = Vec::new();
    for (name, filename, data) in parts {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
        body.extend(data);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[tokio::test(flavor = "multi_thread")]
async fn crashpad_upload_becomes_a_symbolicated_crash_issue() {
    let url = fake_symbolicator().await;
    let t = TestApp::with_config(|c| {
        c.symbolicator = Some(flightbox::process::native::SymbolicatorConfig {
            url,
            store_path: "/difs".into(),
            public_sources: true,
            timeout: std::time::Duration::from_secs(10),
        })
    });
    let event = std::fs::read(format!("{FIXTURES}/crashlab-win/__sentry-event")).unwrap();
    let crumbs = std::fs::read(format!("{FIXTURES}/crashlab-win/__sentry-breadcrumb1")).unwrap();
    // The minidump itself never reaches a real stack walker here; it only has to be one.
    let (ct, body) = multipart(&[
        ("upload_file_minidump", "52e7b2bc.dmp", b"MDMP\x93\xa7\x00\x00 test minidump".to_vec()),
        ("__sentry-event", "__sentry-event", event),
        ("__sentry-breadcrumb1", "__sentry-breadcrumb1", crumbs),
        ("__sentry-breadcrumb2", "__sentry-breadcrumb2", vec![]),
    ]);
    let req = Request::post(format!("/api/{}/minidump/?sentry_client=sentry.native.unity/0.16.1&sentry_key={}", t.project_id, t.public_key))
        .header("content-type", ct)
        .body(Body::from(body))
        .unwrap();
    let (status, _, resp) = t.request(req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(String::from_utf8(resp).unwrap(), "52e7b2bc-6f34-49f5-70ac-0b393346815b");
    assert_eq!(t.drain().await, 1);

    let ev = t.event_json("52e7b2bc6f3449f570ac0b393346815b");
    assert!(ev.get("errors").is_none(), "{:?}", ev.get("errors"));
    let exc = &ev["exception"]["values"][0];
    assert_eq!(exc["type"], "EXCEPTION_ACCESS_VIOLATION / 0x6fffff3fcf77");
    assert_eq!(exc["mechanism"]["type"], "minidump");
    let frames = exc["stacktrace"]["frames"].as_array().unwrap();
    let names: Vec<&str> = frames.iter().rev().filter_map(|f| f["function"].as_str()).collect();
    assert_eq!(
        &names[..6],
        &[
            "mono_jit_runtime_invoke(_MonoMethod*, void*, void**, _MonoObject**, _MonoError*)",
            "do_runtime_invoke(_MonoMethod*, void*, void**, _MonoObject**, _MonoError*)",
            "mono_runtime_try_invoke(_MonoMethod*, void*, void**, _MonoObject**, _MonoError*)",
            "mono_runtime_invoke(_MonoMethod*, void*, void**, _MonoObject**)",
            "Coroutine::Run(bool*)",
            "DelayedCallManager::Update(int)",
        ]
    );
    assert!(frames.iter().all(|f| f.get("lineno") != Some(&Value::from(0))), "no lineno 0 (Sentry copies truthy values only)");
    // Unity's engine frames are classified by Sentry's rules.
    let unity = frames.iter().find(|f| f["function"] == "Coroutine::Run(bool*)").unwrap();
    assert_eq!(unity["data"]["category"], "framework");
    assert_eq!(ev["threads"]["values"][0]["crashed"], true);

    // Context from sentry-native's event, breadcrumbs from its ring file.
    assert_eq!(ev["release"], "crashlab@1.0.0");
    assert_eq!(ev["environment"], "playtest");
    assert_eq!(ev["contexts"]["os"]["name"], "Windows");
    assert_eq!(ev["breadcrumbs"]["values"].as_array().unwrap().len(), 7);

    let issue = t.query_str("SELECT title || ' | ' || level || ' | ' || is_crash || ' | ' || culprit FROM issues");
    assert_eq!(
        issue,
        "EXCEPTION_ACCESS_VIOLATION / 0x6fffff3fcf77: Fatal Error: EXCEPTION_ACCESS_VIOLATION / 0x6fffff3fcf77 | fatal | 1 | mono_jit_runtime_invoke(_MonoMethod*, void*, void**, _MonoObject**, _MonoError*) (mini-runtime.c)"
    );
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM attachments WHERE attachment_type = 'event.minidump'"), 1);
    // The minidump expires before the event: it holds pieces of the player's memory.
    assert!(t.query_i64("SELECT expires_at - created_at FROM attachments") <= 30 * 86400 + 5);
}

/// The request crashpad itself sent (Crashpad/0.8.0 over WinHTTP, from the crashlab Windows
/// player under Wine): gzip-compressed, chunked multipart with `guid`, sentry-native's
/// `__sentry-event` / breadcrumbs and the minidump.
#[tokio::test(flavor = "multi_thread")]
async fn real_crashpad_upload() {
    let url = fake_symbolicator().await;
    let t = TestApp::with_config(|c| {
        c.symbolicator = Some(flightbox::process::native::SymbolicatorConfig {
            url,
            store_path: "/difs".into(),
            public_sources: true,
            timeout: std::time::Duration::from_secs(10),
        })
    });
    let meta: Value = serde_json::from_slice(&std::fs::read(format!("{FIXTURES}/crashpad/upload.json")).unwrap()).unwrap();
    let uri = meta["uri"].as_str().unwrap().replace("{key}", &t.public_key).replace("/api/1/", &format!("/api/{}/", t.project_id));
    let mut req = Request::post(uri);
    for h in meta["headers"].as_array().unwrap() {
        req = req.header(h[0].as_str().unwrap(), h[1].as_str().unwrap());
    }
    let body = std::fs::read(format!("{FIXTURES}/crashpad/upload.body")).unwrap();
    let (status, _, resp) = t.request(req.body(Body::from(body)).unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&resp));
    assert_eq!(String::from_utf8(resp).unwrap(), "c8c91231-e89c-43ca-edcc-7a51b1bd2878");
    assert_eq!(t.drain().await, 1);
    let ev = t.event_json("c8c91231e89c43caedcc7a51b1bd2878");
    assert_eq!(ev["sdk"]["name"], "sentry.native.unity");
    assert_eq!(ev["level"], "fatal");
    assert_eq!(ev["breadcrumbs"]["values"].as_array().unwrap().len(), 7);
    assert_eq!(ev["exception"]["values"][0]["mechanism"]["type"], "minidump");
    let size = t.query_i64("SELECT size FROM attachments WHERE attachment_type = 'event.minidump'");
    assert!(size > 60_000_000, "the whole minidump arrived ({size} bytes)");
}
