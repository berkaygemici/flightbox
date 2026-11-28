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

const RULES: &str = "/api/0/projects/studio/my-game/alert-rules/";

#[tokio::test(flavor = "multi_thread")]
async fn issue_alerts_reach_discord_and_are_throttled() {
    let (hook, inbox) = fake_discord().await;
    let t = TestApp::new();
    let (s, rule) = t
        .api("POST", RULES, Some(json!({
            "name": "Playtest errors",
            "conditions": [{"type": "new_issue"}, {"type": "frequency", "count": 1, "window_minutes": 60}],
            "filters": {"environment": ["playtest"]},
            "actions": [{"type": "discord", "webhook_url": hook}],
            "frequency_minutes": 30
        })))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{rule}");

    t.send_envelope(fresh("exception", None)).await;
    t.drain().await;
    assert_eq!(titles(&inbox), vec!["**New issue** · Playtest errors | MY-GAME-1: System.InvalidOperationException: Inventory owner is missing"]);
    let msg = inbox.lock().unwrap()[0].clone();
    let fields: Vec<String> = msg["embeds"][0]["fields"].as_array().unwrap().iter().map(|f| format!("{}={}", f["name"].as_str().unwrap(), f["value"].as_str().unwrap())).collect();
    assert_eq!(fields, vec!["Count=1", "Users=1", "Environment=playtest", "Release=crashlab@1.0.0"]);
    assert!(msg["embeds"][0]["url"].as_str().unwrap().starts_with("http://flightbox.test/"));

    // Second event: the frequency condition (more than 1 in 60 min) fires once.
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
    assert_eq!(titles(&inbox), vec!["**Crash** · Demo crashes | MY-GAME-2: Out of memory"]);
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

type Hits = Arc<Mutex<Vec<(String, axum::http::HeaderMap, Vec<u8>)>>>;

/// A stand-in for a team's own server and Slack: records requests; `/flaky` fails once with
/// 503 and `/gone` always answers 410.
async fn fake_receiver() -> (String, Hits) {
    let hits: Hits = Arc::default();
    let h2 = hits.clone();
    let flaky = Arc::new(Mutex::new(0));
    let app = axum::Router::new().fallback(move |req: Request<Body>| {
        let (h, flaky) = (h2.clone(), flaky.clone());
        async move {
            let path = req.uri().path().to_string();
            let headers = req.headers().clone();
            let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap().to_vec();
            h.lock().unwrap().push((path.clone(), headers, body));
            match path.as_str() {
                "/gone" => (StatusCode::GONE, [("retry-after", "0")], "no such hook").into_response(),
                "/flaky" if { let mut n = flaky.lock().unwrap(); *n += 1; *n == 1 } => (StatusCode::SERVICE_UNAVAILABLE, [("retry-after", "0.1")], "busy").into_response(),
                _ => (StatusCode::OK, [("retry-after", "0")], "ok").into_response(),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), hits)
}

use axum::response::IntoResponse;

#[tokio::test(flavor = "multi_thread")]
async fn signed_webhook_slack_retries_and_delivery_log() {
    let (base, hits) = fake_receiver().await;
    let t = TestApp::new();
    let (s, rule) = t
        .api("POST", RULES, Some(json!({
            "name": "Everything",
            "conditions": [{"type": "new_issue"}],
            "actions": [
                {"type": "webhook", "url": format!("{base}/hook"), "secret": "s3cret", "headers": {"X-Team": "qa"}},
                {"type": "slack", "webhook_url": format!("{base}/flaky")},
                {"type": "mattermost", "webhook_url": format!("{base}/gone")}
            ]
        })))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{rule}");

    t.send_envelope(fresh("exception", None)).await;
    t.drain().await;
    let hits = hits.lock().unwrap().clone();
    let paths: Vec<&str> = hits.iter().map(|(p, _, _)| p.as_str()).collect();
    // The webhook once, Slack twice (503 then 200), Mattermost once (410 is final).
    assert_eq!(paths, vec!["/hook", "/flaky", "/flaky", "/gone"]);

    // The generic webhook: Sentry's integration platform headers, verifiable with the secret.
    let (_, headers, body) = &hits[0];
    let h = |k: &str| headers.get(k).unwrap().to_str().unwrap().to_string();
    assert_eq!(h("sentry-hook-resource"), "event_alert");
    assert_eq!(h("sentry-hook-signature"), flightbox::notify::sign("s3cret", body));
    assert_eq!(h("x-team"), "qa");
    assert!(h("user-agent").starts_with("flightbox/"));
    let v: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(v["action"], "triggered");
    assert_eq!(v["data"]["triggered_rule"], "Everything");
    assert_eq!(v["data"]["event"]["short_id"], "MY-GAME-1");
    assert_eq!(v["data"]["event"]["title"], "System.InvalidOperationException: Inventory owner is missing");
    assert_eq!(v["data"]["event"]["release"], "crashlab@1.0.0");
    assert_eq!(v["data"]["event"]["issue_url"], "http://flightbox.test/studio/my-game/issues/1");

    // Slack got Block Kit with a link to the issue.
    let slack: Value = serde_json::from_slice(&hits[2].2).unwrap();
    assert!(slack["attachments"][0]["blocks"][0]["text"]["text"].as_str().unwrap().starts_with("*<http://flightbox.test/studio/my-game/issues/1|MY-GAME-1: "));

    // The delivery log says what happened to each, newest first.
    let id = rule["id"].as_str().unwrap();
    let (_, log) = t.api("GET", &format!("{RULES}{id}/deliveries/"), None).await;
    let rows: Vec<String> = log.as_array().unwrap().iter().map(|d| format!("{} {} {} {}", d["channel"].as_str().unwrap(), d["status"], d["attempts"], d["ok"])).collect();
    assert_eq!(rows, vec!["mattermost 410 1 false", "slack 200 2 true", "webhook 200 1 true"]);
    assert!(log[0]["error"].as_str().unwrap().contains("no such hook"));
    // Only the host is stored: webhook paths carry tokens.
    assert_eq!(log[0]["target"], base.trim_start_matches("http://"));
    let (_, listed) = t.api("GET", RULES, None).await;
    assert_eq!(listed[0]["lastDelivery"]["ok"], json!(false));
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM alert_fires WHERE delivered = 1"), 1);

    // The test endpoint reports per action.
    let (s, v) = t.api("POST", &format!("{RULES}{id}/test/"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["sent"], json!(false));
    let oks: Vec<bool> = v["results"].as_array().unwrap().iter().map(|r| r["ok"].as_bool().unwrap()).collect();
    assert_eq!(oks, vec![true, true, false]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rule_sends_one_message_per_event() {
    let (hook, inbox) = fake_discord().await;
    let t = TestApp::new();
    t.api("POST", RULES, Some(json!({
        "name": "Crashes", "conditions": [{"type": "new_issue"}, {"type": "fatal"}],
        "actions": [{"type": "discord", "webhook_url": hook}]
    }))).await;
    let req = Request::post(format!("/api/{}/store/", t.project_id))
        .header("x-sentry-auth", format!("Sentry sentry_key={}", t.public_key))
        .body(Body::from(r#"{"message":"Out of memory","level":"fatal","platform":"native"}"#))
        .unwrap();
    assert_eq!(t.request(req).await.0, StatusCode::OK);
    t.drain().await;
    // New and fatal: one message that names both, crash first.
    assert_eq!(titles(&inbox), vec!["**Crash · New issue** · Crashes | MY-GAME-1: Out of memory"]);
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM alert_fires WHERE delivered = 1"), 2);
}
