//! Working on issues together: assignment, priority and comments, in Sentry's API shapes.

mod common;

use axum::http::StatusCode;
use common::{TestApp, fixture};
use serde_json::{Value, json};

const ISSUE: &str = "/api/0/organizations/studio/issues/MY-GAME-1/";
const LIST: &str = "/api/0/projects/studio/my-game/issues/";

async fn app_with_issues() -> (TestApp, String, String) {
    let t = TestApp::new();
    for f in ["exception", "nullref"] {
        t.send_envelope(fixture(&format!("crashlab-mac/{f}.envelope"))).await;
    }
    t.drain().await;
    let (s, member) = t.api("POST", "/api/0/organizations/studio/members/", Some(json!({"email": "deniz@studio.test", "name": "Deniz", "password": "long enough pw"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{member}");
    let uid: i64 = member["id"].as_str().unwrap().parse().unwrap();
    let token = flightbox::api::tokens::create_token(&t.app.db.lock(), Some(uid), "member", flightbox::api::users::scopes_for(false)).unwrap();
    (t, member["id"].as_str().unwrap().to_string(), token)
}

fn shorts(v: &Value) -> Vec<String> {
    let mut s: Vec<String> = v.as_array().unwrap().iter().map(|i| i["shortId"].as_str().unwrap().to_string()).collect();
    s.sort();
    s
}

#[tokio::test(flavor = "multi_thread")]
async fn assignment_and_priority() {
    let (t, member_id, _) = app_with_issues().await;

    // Default priority follows the level: both fixtures are errors.
    let (_, v) = t.api("GET", ISSUE, None).await;
    assert_eq!(v["priority"], "medium");
    assert_eq!(v["assignedTo"], Value::Null);

    // Assign by email, as the UI and sentry-cli-style clients send it.
    let (s, v) = t.api("PUT", ISSUE, Some(json!({"assignedTo": "deniz@studio.test", "priority": "high"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["assignedTo"], json!({"type": "user", "id": member_id, "name": "Deniz", "email": "deniz@studio.test"}));
    assert_eq!(v["priority"], "high");
    let (_, v) = t.api("GET", ISSUE, None).await;
    let types: Vec<&str> = v["activity"].as_array().unwrap().iter().map(|a| a["type"].as_str().unwrap()).collect();
    assert_eq!(types[..2], ["set_priority", "assigned"], "newest first: {types:?}");
    assert_eq!(v["activity"][1]["data"]["assigneeEmail"], "deniz@studio.test");
    assert_eq!(v["activity"][1]["user"]["email"], "dev@example.com", "who assigned");

    // Search: assigned to someone, to nobody, by priority.
    let (_, v) = t.api("GET", &format!("{LIST}?query=assigned:deniz@studio.test"), None).await;
    assert!(v.is_array(), "{v}");
    assert_eq!(shorts(&v), ["MY-GAME-1"]);
    let (_, v) = t.api("GET", &format!("{LIST}?query=is:unassigned"), None).await;
    assert_eq!(shorts(&v), ["MY-GAME-2"]);
    let (_, v) = t.api("GET", &format!("{LIST}?query=issue.priority:high"), None).await;
    assert_eq!(shorts(&v), ["MY-GAME-1"]);
    let (_, v) = t.api("GET", &format!("{LIST}?query=issue.priority:[medium,low]"), None).await;
    assert_eq!(shorts(&v), ["MY-GAME-2"]);
    let (s, _) = t.api("GET", &format!("{LIST}?query=issue.priority:urgent"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // assigned:me means the caller.
    let (_, v) = t.api("PUT", &format!("{LIST}?id=2"), Some(json!({"assignedTo": "user:1"}))).await;
    assert_eq!(v["assignedTo"]["email"], "dev@example.com");
    let (_, v) = t.api("GET", &format!("{LIST}?query=assigned:me"), None).await;
    assert_eq!(shorts(&v), ["MY-GAME-2"]);

    // Unassign; unknown people and teams are refused.
    let (_, v) = t.api("PUT", ISSUE, Some(json!({"assignedTo": ""}))).await;
    assert_eq!(v["assignedTo"], Value::Null);
    let (s, _) = t.api("PUT", ISSUE, Some(json!({"assignedTo": "nobody@x.y"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.api("PUT", ISSUE, Some(json!({"assignedTo": "team:1"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.api("PUT", ISSUE, Some(json!({"priority": "urgent"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn comments() {
    let (t, _, member_token) = app_with_issues().await;
    let notes = format!("{ISSUE}comments/");

    let (s, note) = t.api("POST", &notes, Some(json!({"text": "Repro: open the door twice in the lobby."}))).await;
    assert_eq!(s, StatusCode::CREATED, "{note}");
    assert_eq!(note["type"], "note");
    assert_eq!(note["data"]["text"], "Repro: open the door twice in the lobby.");
    assert_eq!(note["user"]["email"], "dev@example.com");
    // The same comment twice is refused, as in Sentry; empty ones too.
    let (s, v) = t.api("POST", &notes, Some(json!({"text": "Repro: open the door twice in the lobby."}))).await;
    assert_eq!((s, v["detail"].as_str().unwrap()), (StatusCode::BAD_REQUEST, "You have already posted that comment."));
    let (s, _) = t.api("POST", &notes, Some(json!({"text": "  "}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // A member comments too; /notes/ is the same endpoint.
    let (s, mine) = t.api_with_token("POST", &format!("{ISSUE}notes/"), Some(json!({"text": "Happens on my machine too."})), &member_token).await;
    assert_eq!(s, StatusCode::CREATED, "{mine}");
    let (_, list) = t.api("GET", &notes, None).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    let (_, issue) = t.api("GET", ISSUE, None).await;
    assert_eq!(issue["numComments"], 2);

    // Only the author edits; the admin may delete anyone's.
    let id = note["id"].as_str().unwrap();
    let (s, _) = t.api_with_token("PUT", &format!("{notes}{id}/"), Some(json!({"text": "hijacked"})), &member_token).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = t.api("PUT", &format!("{notes}{id}/"), Some(json!({"text": "Repro: open the door twice."}))).await;
    assert_eq!((s, v["data"]["text"].as_str().unwrap()), (StatusCode::OK, "Repro: open the door twice."));
    let (s, _) = t.api_with_token("DELETE", &format!("{notes}{id}/"), None, &member_token).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let mid = mine["id"].as_str().unwrap();
    let (s, _) = t.api("DELETE", &format!("{notes}{mid}/"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, list) = t.api("GET", &notes, None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    // Organization tokens (build machines) cannot speak for a person.
    let (s, _) = t.api_with_token("POST", &notes, Some(json!({"text": "from CI"})), &t.org_token.clone()).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn external_links() {
    let (t, _, member_token) = app_with_issues().await;
    let links = "/api/0/organizations/studio/issues/MY-GAME-1/external-links/";
    let (s, gh) = t.api("POST", links, Some(json!({"url": "https://github.com/studio/game/issues/42"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{gh}");
    assert_eq!(gh["displayName"], "GitHub studio/game#42");
    let (_, jira) = t.api("POST", links, Some(json!({"url": "https://studio.atlassian.net/browse/GAME-7"}))).await;
    assert_eq!(jira["displayName"], "Jira GAME-7");
    let (_, own) = t.api("POST", links, Some(json!({"url": "https://tracker.example/t/9", "title": "Inventory rewrite"}))).await;
    assert_eq!(own["displayName"], "Inventory rewrite");
    // The same URL twice is one link and one activity entry.
    let (s, again) = t.api("POST", links, Some(json!({"url": "https://github.com/studio/game/issues/42"}))).await;
    assert_eq!((s, again["id"].clone()), (StatusCode::CREATED, gh["id"].clone()));
    for bad in ["javascript:alert(1)", "github.com/x", "https://a b"] {
        let (s, _) = t.api("POST", links, Some(json!({"url": bad}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }

    // Shown on the issue as Sentry's annotations, and in its activity.
    let (_, issue) = t.api("GET", ISSUE, None).await;
    let names: Vec<&str> = issue["annotations"].as_array().unwrap().iter().map(|a| a["displayName"].as_str().unwrap()).collect();
    assert_eq!(names, ["GitHub studio/game#42", "Jira GAME-7", "Inventory rewrite"]);
    let created = issue["activity"].as_array().unwrap().iter().filter(|a| a["type"] == "create_issue").count();
    assert_eq!(created, 3);

    // Members can unlink; a read-only token cannot link.
    let (s, _) = t.api_with_token("DELETE", &format!("{links}{}/", jira["id"].as_str().unwrap()), None, &member_token).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, list) = t.api("GET", links, None).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    let ro = flightbox::api::tokens::create_token(&t.app.db.lock(), None, "ro", "event:read project:read org:read").unwrap();
    let (s, _) = t.api_with_token("POST", links, Some(json!({"url": "https://github.com/studio/game/issues/43"})), &ro).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}
