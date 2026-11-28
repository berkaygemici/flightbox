//! Alert rules delivered to a stand-in Discord webhook.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::{TestApp, envelope_event_id, fixture, fresh_fixture};
use serde_json::{Value, json};

type Inbox = Arc<Mutex<Vec<Value>>>;

async fn fake_discord() -> (String, Inbox) {
    let inbox: Inbox = Arc::default();
    let i2 = inbox.clone();
    let app = axum::Router::new().route(
        "/api/webhooks/1/token",
        axum::routing::post(move |Json(v): Json<Value>| {
            let i = i2.clone();
            async move {
                i.lock().unwrap().push(v);
                axum::http::StatusCode::NO_CONTENT
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/api/webhooks/1/token"), inbox)
}

fn titles(inbox: &Inbox) -> Vec<String> {
    inbox
        .lock()
        .unwrap()
        .iter()
        .map(|m| format!("{} | {}", m["embeds"][0]["description"].as_str().unwrap().lines().next().unwrap(), m["embeds"][0]["title"].as_str().unwrap()))
        .collect()
}

fn fresh(name: &str, id: Option<&str>) -> Vec<u8> {
    let raw = String::from_utf8(fresh_fixture(&format!("crashlab-mac/{name}.envelope"))).unwrap();
    match id {
        Some(id) => raw.replace(&envelope_event_id(raw.as_bytes()), id).into_bytes(),
        None => raw.into_bytes(),
    }
}

const RULES: &str = "/api/0/projects/sefik-studios/dude-trust-me/alert-rules/";

#[tokio::test(flavor = "multi_thread")]
async fn issue_alerts_reach_discord_and_are_throttled() {
    let (hook, inbox) = fake_discord().await;
    let t = TestApp::new();
    let (s, rule) = t
        .api("POST", RULES, Some(json!({
            "name": "Playtest errors",
            "conditions": [{"type": "new_issue"}, {"type": "frequency", "count": 2, "window_minutes": 60}],
            "filters": {"environment": ["playtest"]},
            "actions": [{"type": "discord", "webhook_url": hook}],
            "frequency_minutes": 30
        })))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{rule}");

    t.send_envelope(fresh("exception", None)).await;
    t.drain().await;
    assert_eq!(titles(&inbox), vec!["**New issue** · Playtest errors | DUDE-TRUST-ME-1: System.InvalidOperationException: Inventory owner is missing"]);
    let msg = inbox.lock().unwrap()[0].clone();
    let fields: Vec<String> = msg["embeds"][0]["fields"].as_array().unwrap().iter().map(|f| format!("{}={}", f["name"].as_str().unwrap(), f["value"].as_str().unwrap())).collect();
    assert_eq!(fields, vec!["Count=1", "Users=1", "Environment=playtest", "Release=crashlab@1.0.0"]);
    assert!(msg["embeds"][0]["url"].as_str().unwrap().starts_with("http://flightbox.test/"));

    // Second event: the frequency condition (2 in 60 min) fires once.
    t.send_envelope(fresh("exception", Some("a0000000000000000000000000000001"))).await;
    t.drain().await;
    assert_eq!(inbox.lock().unwrap().len(), 2);
    assert!(titles(&inbox)[1].starts_with("**2 events in 60 min**"));
    // Third: still above the threshold, but throttled for 30 minutes.
    t.send_envelope(fresh("exception", Some("a0000000000000000000000000000002"))).await;
    t.drain().await;
    assert_eq!(inbox.lock().unwrap().len(), 2);
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM alert_fires WHERE delivered = 1"), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn filters_and_crash_alerts() {
    let (hook, inbox) = fake_discord().await;
    let t = TestApp::new();
    t.api("POST", RULES, Some(json!({
        "name": "Demo crashes", "conditions": [{"type": "fatal"}], "filters": {"environment": ["demo"]},
        "actions": [{"type": "discord", "webhook_url": hook}]
    }))).await;
    // A playtest event is filtered out.
    t.send_envelope(fixture("crashlab-mac/exception.envelope")).await;
    t.drain().await;
    assert!(inbox.lock().unwrap().is_empty());
    // A fatal event in the demo environment fires.
    let req = Request::post(format!("/api/{}/store/", t.project_id))
        .header("x-sentry-auth", format!("Sentry sentry_key={}", t.public_key))
        .body(Body::from(r#"{"message":"Out of memory","level":"fatal","environment":"demo","platform":"native"}"#))
        .unwrap();
    assert_eq!(t.request(req).await.0, StatusCode::OK);
    t.drain().await;
    assert_eq!(titles(&inbox), vec!["**Crash** · Demo crashes | DUDE-TRUST-ME-2: Out of memory"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_free_drop_and_test_endpoint() {
    let (hook, inbox) = fake_discord().await;
    let t = TestApp::new();
    let (_, rule) = t
        .api("POST", RULES, Some(json!({
            "name": "Health", "conditions": [{"type": "crash_free_drop", "threshold": 99.0, "window_minutes": 60, "min_sessions": 2}],
            "actions": [{"type": "discord", "webhook_url": hook}]
        })))
        .await;
    let now = flightbox::process::normalize::iso_ms(flightbox::db::now_ms());
    for (sid, status) in [("s1", "exited"), ("s2", "crashed")] {
        let payload = json!({"sid": sid, "did": sid, "started": now, "timestamp": now, "status": status, "errors": 0, "attrs": {"release": "g@1", "environment": "demo"}});
        let env = format!("{{}}\n{{\"type\":\"session\"}}\n{payload}\n");
        t.send_envelope(env.into_bytes()).await;
    }
    t.drain().await;
    assert_eq!(titles(&inbox), vec!["**Crash-free sessions dropped** · Health | g@1: 50.00% crash-free sessions (demo)"]);

    let id = rule["id"].as_str().unwrap();
    let (s, v) = t.api("POST", &format!("{RULES}{id}/test/"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(inbox.lock().unwrap().len(), 2);
    // Invalid rules are refused.
    let (s, _) = t.api("POST", RULES, Some(json!({"name": "x", "conditions": [{"type": "nope"}], "actions": []}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}
