//! Inbound filters: unwanted releases and messages are dropped before processing and counted.

mod common;

use axum::http::StatusCode;
use common::{TestApp, fixture};
use serde_json::{Value, json};

const PROJECT: &str = "/api/0/projects/studio/my-game/";

async fn filtered(t: &TestApp) -> Vec<(String, i64)> {
    let (_, v) = t.api("GET", &format!("{PROJECT}stats/?statsPeriod=24h"), None).await;
    let mut out: Vec<(String, i64)> = v
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["outcome"] == "filtered")
        .map(|r| (r["reason"].as_str().unwrap().to_string(), r["quantity"].as_i64().unwrap()))
        .collect();
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn releases_and_messages() {
    let t = TestApp::new();
    let (s, v) = t
        .api("PUT", PROJECT, Some(json!({"settings": {"inbound_filters": {
            "error_messages": ["*Inventory owner is missing*", "  "],
        }}})))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["settings"]["inbound_filters"], json!({"error_messages": ["*Inventory owner is missing*"]}));

    // The exception fixture is "System.InvalidOperationException: Inventory owner is missing": dropped.
    t.send_envelope(fixture("crashlab-mac/exception.envelope")).await;
    // The null reference passes.
    t.send_envelope(fixture("crashlab-mac/nullref.envelope")).await;
    t.drain().await;
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM events"), 1);
    assert_eq!(t.query_str("SELECT title FROM issues"), "System.NullReferenceException: Object reference not set to an instance of an object");
    assert_eq!(filtered(&t).await, vec![("error-message".to_string(), 1)]);

    // A release filter drops everything from those builds, attachments included.
    t.api("PUT", PROJECT, Some(json!({"settings": {"inbound_filters": {"releases": ["CRASHLAB@1.0.*"]}}}))).await;
    t.send_envelope(fixture("crashlab-mac/caught.envelope")).await;
    t.drain().await;
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM events"), 1);
    assert_eq!(filtered(&t).await, vec![("error-message".to_string(), 1), ("release-version".to_string(), 1)]);

    // Removing the filter lets the same events through again.
    t.api("PUT", PROJECT, Some(json!({"settings": {"inbound_filters": {"releases": []}}}))).await;
    t.send_envelope(fixture("crashlab-mac/caught.envelope")).await;
    t.drain().await;
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM events"), 2);

    // Bad settings are refused.
    let (s, _) = t.api("PUT", PROJECT, Some(json!({"settings": {"inbound_filters": {"browsers": ["x"]}}}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, v): (StatusCode, Value) = t.api("GET", PROJECT, None).await;
    assert_eq!(v["settings"]["inbound_filters"], json!({"releases": []}));
}
