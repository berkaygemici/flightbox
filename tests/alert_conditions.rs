//! Sentry's other issue alert conditions and filters, and metric alerts that resolve.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::http::StatusCode;
use common::{TestApp, envelope_event_id, fresh_fixture};
use serde_json::{Value, json};

type Inbox = Arc<Mutex<Vec<Value>>>;

async fn receiver(path: &'static str) -> (String, Inbox) {
    let inbox: Inbox = Arc::default();
    let i2 = inbox.clone();
    let app = axum::Router::new().route(
        path,
        axum::routing::post(move |Json(v): Json<Value>| {
            let i = i2.clone();
            async move {
                i.lock().unwrap().push(v);
                StatusCode::ACCEPTED
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}{path}"), inbox)
}

/// "reason · rule | title" of each Discord message.
fn seen(inbox: &Inbox) -> Vec<String> {
    inbox
        .lock()
        .unwrap()
        .iter()
        .map(|m| {
            let d = m["embeds"][0]["description"].as_str().unwrap().lines().next().unwrap().replace("**", "");
            format!("{d} | {}", m["embeds"][0]["title"].as_str().unwrap())
        })
        .collect()
}

/// A real crashlab envelope as a new event, optionally from another player (an id of the same
/// length: the item header carries the byte length).
fn event(name: &str, n: u32, user: Option<&str>) -> Vec<u8> {
    let raw = String::from_utf8(fresh_fixture(&format!("crashlab-mac/{name}.envelope"))).unwrap();
    let mut out = raw.replace(&envelope_event_id(raw.as_bytes()), &format!("{n:032x}"));
    if let Some(u) = user {
        assert_eq!(u.len(), 36);
        out = out.replace("8cc544a8-cedc-4a41-8f3c-bd88d79fdfd9", u);
    }
    out.into_bytes()
}

const RULES: &str = "/api/0/projects/studio/my-game/alert-rules/";

async fn rule(t: &TestApp, hook: &str, conditions: Value, filters: Value) -> String {
    let (s, r) = t
        .api("POST", RULES, Some(json!({"name": "R", "conditions": conditions, "filters": filters, "actions": [{"type": "discord", "webhook_url": hook}], "frequency_minutes": 1})))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    r["id"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn users_and_escalating() {
    let (hook, inbox) = receiver("/hook").await;
    let t = TestApp::new();
    rule(&t, &hook, json!([{"type": "users", "count": 1, "window_minutes": 60}, {"type": "escalating"}]), json!({})).await;
    t.send_envelope(event("nullref", 1, None)).await;
    t.send_envelope(event("nullref", 2, None)).await;
    t.drain().await;
    assert!(seen(&inbox).is_empty(), "one player is not two");
    t.send_envelope(event("nullref", 3, Some("00000000-0000-4000-8000-000000000002"))).await;
    t.drain().await;
    assert_eq!(seen(&inbox), ["2 players in 60 min · R | MY-GAME-1: System.NullReferenceException: Object reference not set to an instance of an object"]);

    // Ignored until one more event, then it escalates.
    let (s, _) = t.api("PUT", "/api/0/organizations/studio/issues/MY-GAME-1/", Some(json!({"status": "ignored", "statusDetails": {"ignoreCount": 1}}))).await;
    assert_eq!(s, StatusCode::OK);
    t.app.db.lock().execute("DELETE FROM alert_fires", []).unwrap();
    t.send_envelope(event("nullref", 4, None)).await;
    t.send_envelope(event("nullref", 5, None)).await;
    t.drain().await;
    assert!(seen(&inbox).iter().any(|m| m.starts_with("Escalating")), "{:?}", seen(&inbox));
}

#[tokio::test(flavor = "multi_thread")]
async fn percent_of_sessions() {
    let (hook, inbox) = receiver("/hook").await;
    let t = TestApp::new();
    rule(&t, &hook, json!([{"type": "percent_sessions", "percent": 2.0, "window_minutes": 60}]), json!({})).await;
    // 60 sessions in the last hour (aggregates, as the Unity SDK sends them).
    let now = flightbox::process::normalize::iso_ms(flightbox::db::now_ms());
    let agg = json!({"aggregates": [{"started": now, "exited": 60}], "attrs": {"release": "crashlab@1.0.0", "environment": "playtest"}});
    t.send_envelope(format!("{{}}\n{{\"type\":\"sessions\"}}\n{agg}\n").into_bytes()).await;
    t.send_envelope(event("nullref", 1, None)).await;
    t.drain().await;
    assert!(seen(&inbox).is_empty(), "1 of 60 is 1.7%");
    t.send_envelope(event("nullref", 2, None)).await;
    t.drain().await;
    assert_eq!(seen(&inbox).len(), 1);
    assert!(seen(&inbox)[0].starts_with("3.3% of sessions in 60 min"), "{:?}", seen(&inbox));
}

#[tokio::test(flavor = "multi_thread")]
async fn filters_like_sentry() {
    let (hook, inbox) = receiver("/hook").await;
    let t = TestApp::new();
    let new = json!([{"type": "frequency", "count": 0, "window_minutes": 60}]);
    let fire = |filters: Value| {
        let (t, hook, new) = (&t, hook.clone(), new.clone());
        async move {
            let (_, r) = t.api("POST", RULES, Some(json!({"name": "F", "conditions": new, "filters": filters, "actions": [{"type": "discord", "webhook_url": hook}]}))).await;
            r["id"].as_str().unwrap().to_string()
        }
    };
    let pass = [
        fire(json!({"tags": [{"key": "OS.NAME", "match": "eq", "value": "macos"}]})).await,
        fire(json!({"attributes": [{"attribute": "exception.type", "match": "co", "value": "nullreference"}, {"attribute": "stacktrace.module", "match": "eq", "value": "Inventory"}]})).await,
        fire(json!({"age": {"newer_than_minutes": 60}, "assigned": "unassigned", "latest_release": true, "priority": ["medium"]})).await,
    ];
    let block = [
        fire(json!({"tags": [{"key": "os.name", "match": "eq", "value": "Windows"}]})).await,
        fire(json!({"attributes": [{"attribute": "exception.type", "match": "nc", "value": "nullreference"}]})).await,
        fire(json!({"age": {"older_than_minutes": 60}})).await,
        fire(json!({"min_events": 5})).await,
        fire(json!({"assigned": "anyone"})).await,
        fire(json!({"priority": ["high"]})).await,
    ];
    t.send_envelope(event("nullref", 1, None)).await;
    t.drain().await;
    let rules_hit: Vec<String> = {
        let c = t.app.db.lock();
        let mut st = c.prepare("SELECT DISTINCT rule_id FROM alert_fires ORDER BY rule_id").unwrap();
        st.query_map([], |r| r.get::<_, i64>(0)).unwrap().map(|r| r.unwrap().to_string()).collect()
    };
    assert_eq!(rules_hit, pass.to_vec(), "blocked: {block:?}");
    assert_eq!(seen(&inbox).len(), 3);
    // Bad filters are refused.
    for bad in [json!({"tags": [{"key": "a", "match": "zz", "value": "b"}]}), json!({"attributes": [{"attribute": "nope", "match": "eq", "value": "x"}]}), json!({"age": {}}), json!({"assigned": "team:1"}), json!({"colour": 1})] {
        let (s, v) = t.api("POST", RULES, Some(json!({"name": "x", "conditions": new, "filters": bad.clone(), "actions": [{"type": "discord", "webhook_url": hook}]}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad} -> {v}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn metric_alerts_fire_once_and_resolve() {
    let (hook, inbox) = receiver("/hook").await;
    let (pd, pages) = receiver("/v2/enqueue").await;
    // SAFETY: the only test in this binary that reads it.
    unsafe { std::env::set_var("FLIGHTBOX_PAGERDUTY_API", &pd) };
    let t = TestApp::new();
    let (s, r) = t
        .api("POST", RULES, Some(json!({
            "name": "Error storm",
            "conditions": [{"type": "error_count", "count": 1, "window_minutes": 60}],
            "filters": {"environment": ["playtest"]},
            "actions": [{"type": "discord", "webhook_url": hook}, {"type": "pagerduty", "routing_key": "0123456789abcdef0123456789abcdef"}],
        })))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    t.send_envelope(event("nullref", 1, None)).await;
    t.drain().await;
    assert!(seen(&inbox).is_empty());
    for n in 2..=4 {
        t.send_envelope(event("nullref", n, None)).await;
    }
    t.drain().await;
    assert_eq!(seen(&inbox), ["Error count over threshold · Error storm | my-game: 2 errors in 60 min (playtest)"], "fires once, not per event");
    assert_eq!(flightbox::alerts::check_metrics(&t.app).await.unwrap(), 0, "still firing: nothing new");

    // The errors age out of the window: the minute tick resolves it.
    t.app.db.lock().execute("UPDATE events SET timestamp = timestamp - 2 * 3600 * 1000", []).unwrap();
    assert_eq!(flightbox::alerts::check_metrics(&t.app).await.unwrap(), 1);
    assert_eq!(seen(&inbox)[1], "Resolved · Error storm | Resolved: my-game: 0 errors in 60 min (playtest)");
    let pages = pages.lock().unwrap().clone();
    assert_eq!(pages.len(), 2);
    assert_eq!((pages[0]["event_action"].clone(), pages[0]["payload"]["severity"].clone()), (json!("trigger"), json!("critical")));
    assert_eq!(pages[1]["event_action"], "resolve");
    assert_eq!(pages[0]["dedup_key"], pages[1]["dedup_key"], "the resolve closes the same incident");
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_free_players_drop_and_recover() {
    let (hook, inbox) = receiver("/hook").await;
    let t = TestApp::new();
    rule(&t, &hook, json!([{"type": "crash_free_users_drop", "threshold": 60.0, "window_minutes": 60, "min_sessions": 2}]), json!({})).await;
    let now = flightbox::process::normalize::iso_ms(flightbox::db::now_ms());
    let send = |sid: &str, did: &str, status: &str| {
        let payload = json!({"sid": sid, "did": did, "started": now, "timestamp": now, "status": status, "errors": 0, "attrs": {"release": "g@1", "environment": "demo"}});
        format!("{{}}\n{{\"type\":\"session\"}}\n{payload}\n").into_bytes()
    };
    t.send_envelope(send("s1", "p1", "exited")).await;
    t.send_envelope(send("s2", "p2", "crashed")).await;
    t.drain().await;
    assert_eq!(seen(&inbox), ["Crash-free players dropped · R | g@1: 50.00% crash-free players (demo)"]);
    // 2 of 3 players without a crash: over the 60% threshold again.
    t.send_envelope(send("s3", "p3", "exited")).await;
    t.drain().await;
    assert_eq!(seen(&inbox)[1], "Resolved · R | Resolved: g@1: 66.67% crash-free players (demo)");
    t.send_envelope(send("s4", "p4", "exited")).await;
    t.drain().await;
    assert_eq!(seen(&inbox).len(), 2, "no repeat while healthy");
}
