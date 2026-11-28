//! Splitting a merged issue again (Sentry's group hashes endpoint and unmerge).

mod common;

use axum::http::StatusCode;
use common::{TestApp, fixture};
use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread")]
async fn unmerge_splits_by_hash() {
    let t = TestApp::new();
    // Two real issues from the crashlab player: the exception twice, the null reference once.
    for f in ["exception", "nullref"] {
        t.send_envelope(fixture(&format!("crashlab-mac/{f}.envelope"))).await;
    }
    let second = String::from_utf8(fixture("crashlab-mac/exception.envelope")).unwrap();
    let id = serde_json::from_str::<Value>(second.lines().next().unwrap()).unwrap()["event_id"].as_str().unwrap().to_string();
    t.send_envelope(second.replace(&id, "0123456789abcdef0123456789abcdef").into_bytes()).await;
    t.drain().await;
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM issues"), 2);

    let (s, v) = t.api("PUT", "/api/0/projects/studio/my-game/issues/?id=1&id=2", Some(json!({"merge": 1}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let parent = v["merge"]["parent"].as_str().unwrap().to_string();
    let issue = format!("/api/0/organizations/studio/issues/{parent}/");
    let (_, merged) = t.api("GET", &issue, None).await;
    assert_eq!(merged["count"], "3");

    // Events stored before v7 had no hash: listing fills it in from the grouper.
    t.app.db.lock().execute("UPDATE events SET primary_hash = NULL", []).unwrap();
    let (s, hashes) = t.api("GET", &format!("{issue}hashes/"), None).await;
    assert_eq!(s, StatusCode::OK, "{hashes}");
    let hashes = hashes.as_array().unwrap().clone();
    assert_eq!(hashes.len(), 2, "{hashes:?}");
    let by_title = |needle: &str| hashes.iter().find(|h| h["latestEvent"]["title"].as_str().unwrap().contains(needle)).unwrap().clone();
    let nullref = by_title("NullReferenceException");
    assert_eq!(nullref["count"], 1);
    assert_eq!(by_title("Inventory owner is missing")["count"], 2);

    // Unmerging every hash would leave the issue empty.
    let all = hashes.iter().map(|h| format!("id={}", h["id"].as_str().unwrap())).collect::<Vec<_>>().join("&");
    let (s, _) = t.api("PUT", &format!("{issue}hashes/?{all}"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, out) = t.api("PUT", &format!("{issue}hashes/?id={}", nullref["id"].as_str().unwrap()), None).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{out}");
    assert_eq!(out["events"], 1);
    let new_issue = format!("/api/0/organizations/studio/issues/{}/", out["id"].as_str().unwrap());
    let (_, split) = t.api("GET", &new_issue, None).await;
    assert_eq!(split["title"], "System.NullReferenceException: Object reference not set to an instance of an object");
    assert_eq!((split["count"].clone(), split["status"].clone()), (json!("1"), json!("unresolved")));
    assert_eq!(split["userCount"], 1);
    let (_, rest) = t.api("GET", &issue, None).await;
    assert_eq!(rest["count"], "2");
    assert_eq!(rest["title"], "System.InvalidOperationException: Inventory owner is missing");
    // Tags follow their events.
    let (_, tags) = t.api("GET", &format!("{new_issue}tags/"), None).await;
    let total: i64 = tags.as_array().unwrap().iter().find(|g| g["key"] == "level").map(|g| g["totalValues"].as_i64().unwrap()).unwrap();
    assert_eq!(total, 1);
    // Both sides say what happened.
    let kinds = |v: &Value| v["activity"].as_array().unwrap().iter().map(|a| a["type"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert!(kinds(&rest).contains(&"unmerge_source".to_string()), "{:?}", kinds(&rest));
    assert!(kinds(&split).contains(&"unmerge_destination".to_string()));

    // A new null reference goes to the split-off issue, not back to the merged one.
    let again = String::from_utf8(fixture("crashlab-mac/nullref.envelope")).unwrap();
    let nid = serde_json::from_str::<Value>(again.lines().next().unwrap()).unwrap()["event_id"].as_str().unwrap().to_string();
    t.send_envelope(again.replace(&nid, "fedcba9876543210fedcba9876543210").into_bytes()).await;
    t.drain().await;
    let (_, split) = t.api("GET", &new_issue, None).await;
    assert_eq!(split["count"], "2");
    let (_, rest) = t.api("GET", &issue, None).await;
    assert_eq!(rest["count"], "2");
}
