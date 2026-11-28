//! A project's own fingerprint and stack trace rules (Sentry's fingerprintingRules and
//! groupingEnhancements), with real crashlab events.

mod common;

use axum::http::StatusCode;
use common::{TestApp, fixture};
use serde_json::{Value, json};

const PROJECT: &str = "/api/0/projects/studio/my-game/";

fn titles(t: &TestApp) -> Vec<String> {
    let c = t.app.db.lock();
    let mut st = c.prepare("SELECT title FROM issues ORDER BY id").unwrap();
    st.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn fingerprint_rules_regroup_and_rename() {
    // Without rules, the two Inventory errors are two issues.
    let plain = TestApp::new();
    for f in ["exception", "nullref"] {
        plain.send_envelope(fixture(&format!("crashlab-mac/{f}.envelope"))).await;
    }
    plain.drain().await;
    assert_eq!(titles(&plain).len(), 2);

    let t = TestApp::new();
    let rules = "# Everything Inventory throws is one problem\nstack.module:Inventory -> inventory title=\"Inventory: {{ error.type }}\"\n";
    let (s, p) = t.api("PUT", PROJECT, Some(json!({"fingerprintingRules": rules}))).await;
    assert_eq!(s, StatusCode::OK, "{p}");
    assert_eq!(p["fingerprintingRules"], rules);
    for f in ["exception", "nullref"] {
        t.send_envelope(fixture(&format!("crashlab-mac/{f}.envelope"))).await;
    }
    t.drain().await;
    assert_eq!(titles(&t), ["Inventory: System.InvalidOperationException"]);
    let (_, ev) = t.api("GET", "/api/0/organizations/studio/issues/MY-GAME-1/events/latest/", None).await;
    assert_eq!(ev["fingerprints"].as_array().map(|a| a.len()), Some(1), "{}", ev["fingerprints"]);
    // The event remembers which rule grouped it.
    let stored: Value = {
        let c = t.app.db.lock();
        let blob: Vec<u8> = c.query_row("SELECT data FROM events ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).unwrap();
        flightbox::db::unpack(&blob).unwrap()
    };
    assert_eq!(stored["_fingerprint_info"]["matched_rule"]["text"], "module:\"Inventory\" -> \"inventory\" title=\"Inventory: {{ error.type }}\"");
    assert_eq!(stored["fingerprint"], json!(["inventory"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn stack_trace_rules_change_in_app() {
    let t = TestApp::new();
    let (s, v) = t.api("PUT", PROJECT, Some(json!({"groupingEnhancements": "stack.module:Inventory -app\n"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    t.send_envelope(fixture("crashlab-mac/exception.envelope")).await;
    t.drain().await;
    let c = t.app.db.lock();
    let blob: Vec<u8> = c.query_row("SELECT data FROM events", [], |r| r.get(0)).unwrap();
    let ev = flightbox::db::unpack(&blob).unwrap();
    let frames = ev.pointer("/exception/values/0/stacktrace/frames").unwrap().as_array().unwrap();
    let inv: Vec<&Value> = frames.iter().filter(|f| f["module"] == "Inventory").collect();
    assert!(!inv.is_empty());
    for f in inv {
        assert_eq!(f["in_app"], false, "{f}");
        assert_eq!(f["data"]["orig_in_app"], 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_rules_are_refused_with_the_line() {
    let t = TestApp::new();
    let (s, v) = t.api("PUT", PROJECT, Some(json!({"fingerprintingRules": "error.type:A -> a\nbogus:1 -> b"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["detail"].as_str().unwrap().contains("line 2"), "{v}");
    let (s, v) = t.api("PUT", PROJECT, Some(json!({"groupingEnhancements": "stack.module:X -app\nstack.nope:Y +app"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["detail"].as_str().unwrap().contains("line 2"), "{v}");
    // Nothing was saved.
    let (_, p) = t.api("GET", PROJECT, None).await;
    assert_eq!((p["fingerprintingRules"].clone(), p["groupingEnhancements"].clone()), (json!(""), json!("")));
}
