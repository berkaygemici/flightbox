//! End to end through the HTTP router with real envelopes from the Sentry Unity SDK 4.8.0
//! (crashlab test player, Mono, macOS).

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::{TestApp, envelope_event_id, fixture};
use serde_json::Value;

const ALL: &[&str] = &[
    "session-start", "exception", "caught", "logerror", "nullref", "feedback-anchor", "feedback", "anr", "session-exit",
];

#[tokio::test]
async fn real_unity_envelopes_become_issues() {
    let t = TestApp::new();
    t.store_pdb();
    for name in ALL {
        let (status, body) = t.send_envelope(fixture(&format!("crashlab-mac/{name}.envelope"))).await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
    }
    assert_eq!(t.drain().await, ALL.len());

    // Five issues: exception, caught (file), null ref, ANR, and one for the two log messages.
    // Both messages were logged with an attached stack trace from the same call path
    // (CrashLab.Start → Run), and Sentry groups by the stack before the message
    // (threads:v1 outranks message:v1 in strategies/configurations.py).
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM issues"), 5);
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM events"), 6);

    let raw = fixture("crashlab-mac/exception.envelope");
    let ev = t.event_json(&envelope_event_id(&raw));
    let frames = ev.pointer("/exception/values/0/stacktrace/frames").unwrap().as_array().unwrap();
    let lines: Vec<(String, i64)> = frames
        .iter()
        .map(|f| (f["filename"].as_str().unwrap_or("").to_string(), f["lineno"].as_i64().unwrap_or(0)))
        .collect();
    assert_eq!(lines, vec![("CrashLab.cs".into(), 59), ("Inventory.cs".into(), 12), ("Inventory.cs".into(), 19)]);
    assert!(ev.get("missing_debug_ids").is_none());
    // Scrubbed before storage: the machine name and the user directory in module paths.
    assert!(ev.pointer("/contexts/device/name").is_none(), "device name was sent ({})", "player-mac");
    let code_file = ev.pointer("/debug_meta/images/0/code_file").unwrap().as_str().unwrap();
    assert!(code_file.starts_with("/Users/[user]/"), "{code_file}");

    let title = t.query_str("SELECT title || ' | ' || culprit FROM issues WHERE short_id = 1");
    assert_eq!(title, "System.InvalidOperationException: Inventory owner is missing | Inventory in CountItems");

    // OS parsed from Unity's raw description, user from the installation id.
    let tags: Value = serde_json::from_str(&t.query_str(&format!("SELECT tags FROM events WHERE event_id = '{}'", envelope_event_id(&raw)))).unwrap();
    assert_eq!(tags["os.name"], "macOS");
    assert_eq!(tags["environment"], "playtest");
    assert_eq!(tags["release"], "crashlab@1.0.0");
    assert!(tags["user"].as_str().unwrap().starts_with("id:"));

    // ANR: Sentry Unity's watchdog exception, grouped and titled.
    assert_eq!(
        t.query_i64("SELECT COUNT(*) FROM issues WHERE title LIKE 'Sentry.Unity.Integrations.ApplicationNotRespondingException%'"),
        1
    );

    // Feedback is linked to its event's issue.
    let fb = t.query_str("SELECT message || ' / ' || email FROM feedback");
    assert_eq!(fb, "The game froze when I opened the door / tester@example.com");
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM feedback f JOIN events e ON e.issue_id = f.issue_id AND e.event_id = f.associated_event_id WHERE e.title = 'crashlab: feedback anchor'"), 1);

    // Sessions from these envelopes: an earlier run killed without a clean exit (abnormal), the
    // run that sent the errors (errored), the hang run (the SDK marked it crashed together with
    // its ANR event) and a fresh one.
    assert_eq!(
        t.query_str("SELECT group_concat(status, ',') FROM (SELECT status FROM app_sessions ORDER BY status)"),
        "abnormal,crashed,errored,ok"
    );
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM releases WHERE version = 'crashlab@1.0.0'"), 1);
}

#[tokio::test]
async fn same_event_twice_counts_once_and_same_problem_groups() {
    let t = TestApp::new();
    let raw = fixture("crashlab-mac/exception.envelope");
    t.send_envelope(raw.clone()).await;
    t.send_envelope(raw).await;
    t.drain().await;
    assert_eq!(t.query_i64("SELECT times_seen FROM issues"), 1);

    // A second unhandled exception from the same code path but another event id joins the issue.
    let raw = String::from_utf8(fixture("crashlab-mac/exception.envelope")).unwrap();
    let id = envelope_event_id(raw.as_bytes());
    let other = raw.replace(&id, "0123456789abcdef0123456789abcdef");
    let (s, _) = t.send_envelope(other.into_bytes()).await;
    assert_eq!(s, StatusCode::OK);
    t.drain().await;
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM issues"), 1);
    assert_eq!(t.query_i64("SELECT times_seen FROM issues"), 2);
}

#[tokio::test]
async fn pdb_uploaded_later_reprocesses_the_event() {
    let t = TestApp::new();
    let raw = fixture("crashlab-mac/exception.envelope");
    let id = envelope_event_id(&raw);
    t.send_envelope(raw).await;
    t.drain().await;
    let before = t.event_json(&id);
    assert!(before.pointer("/exception/values/0/stacktrace/frames/2/lineno").is_none(), "no PDB yet");
    let debug_id = before["debug_meta"]["images"][0]["debug_id"].as_str().unwrap().to_string();
    let missing = t.query_str("SELECT missing_debug_ids FROM events");
    assert_eq!(missing, format!("[\"{debug_id}\"]"));

    t.store_pdb();
    let n = flightbox::reprocess::schedule_for_debug_id(&t.app, t.project_id, &debug_id).await.unwrap();
    assert_eq!(n, 1);
    t.drain().await;
    let after = t.event_json(&id);
    assert_eq!(after.pointer("/exception/values/0/stacktrace/frames/2/lineno").and_then(Value::as_i64), Some(19));
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM events WHERE missing_debug_ids IS NULL"), 1);
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM issue_activity WHERE type = 'reprocess'"), 1);
}

#[tokio::test]
async fn auth_is_required_and_checked() {
    let t = TestApp::new();
    let body = fixture("crashlab-mac/exception.envelope");
    // No auth at all (the fixture envelope header has no DSN).
    let req = Request::post(format!("/api/{}/envelope/", t.project_id)).body(Body::from(body.clone())).unwrap();
    assert_eq!(t.request(req).await.0, StatusCode::UNAUTHORIZED);
    // Unknown key.
    let req = Request::post(format!("/api/{}/envelope/", t.project_id))
        .header("x-sentry-auth", "Sentry sentry_key=00000000000000000000000000000000")
        .body(Body::from(body.clone()))
        .unwrap();
    assert_eq!(t.request(req).await.0, StatusCode::FORBIDDEN);
    // Wrong project id in the URL.
    let req = Request::post("/api/999/envelope/")
        .header("x-sentry-auth", format!("Sentry sentry_key={}", t.public_key))
        .body(Body::from(body.clone()))
        .unwrap();
    assert_eq!(t.request(req).await.0, StatusCode::BAD_REQUEST);
    // Key in the query string, gzip body (as sentry-native sends with zlib support).
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&body).unwrap();
    let req = Request::post(format!("/api/{}/envelope/?sentry_key={}&sentry_version=7", t.project_id, t.public_key))
        .header("content-encoding", "gzip")
        .body(Body::from(gz.finish().unwrap()))
        .unwrap();
    assert_eq!(t.request(req).await.0, StatusCode::OK);
    assert_eq!(t.drain().await, 1);
}

#[tokio::test]
async fn key_rate_limit_answers_like_relay() {
    let t = TestApp::new();
    t.app.db.lock().execute("UPDATE project_keys SET rate_limit_count = 1, rate_limit_window = 60", []).unwrap();
    let body = fixture("crashlab-mac/exception.envelope");
    let (s, _) = t.send_envelope(body.clone()).await;
    assert_eq!(s, StatusCode::OK);
    let req = Request::post(format!("/api/{}/envelope/", t.project_id))
        .header("x-sentry-auth", format!("Sentry sentry_key={}", t.public_key))
        .body(Body::from(body))
        .unwrap();
    let (status, headers, _) = t.request(req).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let rl = headers.get("x-sentry-rate-limits").unwrap().to_str().unwrap();
    assert!(rl.ends_with(":error;default;attachment;attachment_item:key:key_quota"), "{rl}");
    assert!(headers.get("retry-after").is_some());
    // Sessions are not limited.
    let (s, _) = t.send_envelope(fixture("crashlab-mac/session-start.envelope")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(t.query_i64("SELECT SUM(quantity) FROM outcomes WHERE outcome = 'rate_limited'"), 1);
}

#[tokio::test]
async fn store_endpoint_accepts_json_events() {
    let t = TestApp::new();
    let req = Request::post(format!("/api/{}/store/", t.project_id))
        .header("x-sentry-auth", format!("Sentry sentry_key={}", t.public_key))
        .header("content-type", "application/json")
        .body(Body::from(r#"{"message":"Player 42 disconnected","level":"warning","platform":"csharp"}"#))
        .unwrap();
    let (status, _, body) = t.request(req).await;
    assert_eq!(status, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["id"].as_str().unwrap().len(), 32);
    t.drain().await;
    assert_eq!(t.query_str("SELECT title FROM issues"), "Player 42 disconnected");
    assert_eq!(t.query_str("SELECT level FROM issues"), "warning");
}
