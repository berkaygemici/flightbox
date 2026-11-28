//! Suspect commits from `sentry-cli releases set-commits` (commits with their patch_set) and a
//! real, symbolicated crashlab event.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::{TestApp, fixture};
use serde_json::{Value, json};

fn commit(id: &str, who: &str, email: &str, msg: &str, files: &[&str]) -> Value {
    json!({
        "id": id, "repository": "studio/crashlab", "author_name": who, "author_email": email,
        "message": msg, "timestamp": "2026-11-28T10:00:00+01:00",
        "patch_set": files.iter().map(|f| json!({"path": f, "type": "M"})).collect::<Vec<_>>(),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn commits_that_touched_the_crashing_file() {
    let t = TestApp::new();
    t.store_pdb();
    let (s, _) = t.api("POST", "/api/0/organizations/studio/releases/", Some(json!({"version": "crashlab@1.0.0", "projects": ["my-game"]}))).await;
    assert!(s.is_success());
    // What `sentry-cli releases set-commits --auto` sends without a repository integration.
    let (s, v) = t
        .api("PUT", "/api/0/organizations/studio/releases/crashlab@1.0.0/", Some(json!({"commits": [
            commit("c3", "Deniz", "deniz@studio.test", "Inventory: count items in slots", &["Assets/CrashLab/Inventory.cs"]),
            commit("c2", "Ali", "ali@studio.test", "Shop prices", &["Assets/CrashLab/Shop.cs", "README.md"]),
            commit("c1", "Ece", "ece@studio.test", "Another Inventory", &["Assets/Other/Inventory.cs"]),
        ]})))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // A member with Deniz's email gets linked.
    t.api("POST", "/api/0/organizations/studio/members/", Some(json!({"email": "deniz@studio.test", "name": "Deniz Y.", "password": "long enough pw"}))).await;

    t.send_envelope(fixture("crashlab-mac/exception.envelope")).await;
    t.drain().await;
    let eid = t.query_str("SELECT event_id FROM events");
    let (s, v) = t.api("GET", &format!("/api/0/projects/studio/my-game/events/{eid}/committers/"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let committers = v["committers"].as_array().unwrap();
    assert_eq!(committers.len(), 1, "only the commit to this very file: {v}");
    assert_eq!(committers[0]["author"]["name"], "Deniz Y.");
    assert!(committers[0]["author"]["id"].is_string());
    let c = &committers[0]["commits"][0];
    assert_eq!(c["id"], "c3");
    assert_eq!(c["score"], 3, "Assets/CrashLab/Inventory.cs against /crashlab/Assets/CrashLab/Inventory.cs");
    assert_eq!(c["suspectCommitType"], "via commit in release");

    // An AI assistant sees it with the issue.
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_issue", "arguments": {"issue": "MY-GAME-1"}}});
    let req = Request::post("/mcp")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-06-18")
        .header("authorization", format!("Bearer {}", t.user_token))
        .body(Body::from(msg.to_string()))
        .unwrap();
    let (_, _, body) = t.request(req).await;
    let out: Value = serde_json::from_slice(&body).unwrap();
    let text = out["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("- Suspect commit: c3 \"Inventory: count items in slots\" by Deniz Y. (changed Assets/CrashLab/Inventory.cs)"), "{text}");

    // Without file lists (refs only) nothing is suspected.
    t.api("PUT", "/api/0/organizations/studio/releases/crashlab@1.0.0/", Some(json!({"refs": [{"repository": "studio/crashlab", "commit": "c3"}]}))).await;
    let (_, v) = t.api("GET", &format!("/api/0/projects/studio/my-game/events/{eid}/committers/"), None).await;
    assert_eq!(v["committers"], json!([]));
}
