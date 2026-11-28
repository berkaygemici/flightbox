//! The issue/event API on top of real Unity events.

mod common;

use axum::http::StatusCode;
use common::{TestApp, envelope_event_id, fixture, fresh_fixture};
use serde_json::{Value, json};

const ISSUES: &str = "/api/0/projects/studio/my-game/issues/";

async fn loaded() -> TestApp {
    let t = TestApp::new();
    t.store_pdb();
    for name in ["exception", "caught", "logerror", "nullref", "anr", "session-start"] {
        let (s, _) = t.send_envelope(fresh_fixture(&format!("crashlab-mac/{name}.envelope"))).await;
        assert_eq!(s, StatusCode::OK);
    }
    t.drain().await;
    t
}

fn titles(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|i| i["title"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn auth_is_required() {
    let t = TestApp::new();
    let (s, _) = t.api_with_token("GET", ISSUES, None, "sntryu_wrong").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = t.api("GET", "/api/0/", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["user"]["email"], "dev@example.com");
    // An org token cannot read another organization.
    let (s, _) = t.api_with_token("GET", "/api/0/organizations/other/", None, &t.org_token.clone()).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn list_and_search() {
    let t = loaded().await;
    let (s, v) = t.api("GET", ISSUES, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 5, "{v}");
    let first = &v[0];
    assert!(first["shortId"].as_str().unwrap().starts_with("MY-GAME-"));
    assert_eq!(first["project"]["slug"], "my-game");
    assert_eq!(first["stats"]["24h"].as_array().unwrap().len(), 24);

    let (_, v) = t.api("GET", &format!("{ISSUES}?query=NullReference"), None).await;
    assert_eq!(titles(&v), vec!["System.NullReferenceException: Object reference not set to an instance of an object"]);
    let (_, v) = t.api("GET", &format!("{ISSUES}?query=os.name:macOS%20handled:yes"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 1, "only the caught exception is handled: {v}");
    let (_, v) = t.api("GET", &format!("{ISSUES}?query=release:latest&environment=playtest"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 5);
    let (_, v) = t.api("GET", &format!("{ISSUES}?environment=production"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 0);
    let (_, v) = t.api("GET", &format!("{ISSUES}?query=!level:error"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 0, "all of them are errors");
    let (s, _) = t.api("GET", &format!("{ISSUES}?query=is:nonsense"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // Pagination.
    let (_, v) = t.api("GET", &format!("{ISSUES}?limit=2"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 2);
    let (_, v) = t.api("GET", &format!("{ISSUES}?limit=2&cursor=0:4:0"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn resolve_and_regress_through_the_api() {
    let t = loaded().await;
    let id = t.query_i64("SELECT id FROM issues WHERE title LIKE 'System.InvalidOperationException%'");
    let path = format!("/api/0/organizations/studio/issues/{id}/");
    let (s, v) = t.api("PUT", &path, Some(json!({"status": "resolved"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "resolved");
    let (_, v) = t.api("GET", ISSUES, None).await;
    assert_eq!(v.as_array().unwrap().len(), 4, "resolved issues leave the default query");

    // The same crash again, as a new event: regression.
    let raw = String::from_utf8(fixture("crashlab-mac/exception.envelope")).unwrap();
    let again = raw.replace(&envelope_event_id(raw.as_bytes()), "fedcba9876543210fedcba9876543210");
    t.send_envelope(again.into_bytes()).await;
    t.drain().await;
    let (_, v) = t.api("GET", &path, None).await;
    assert_eq!(v["status"], "unresolved");
    assert_eq!(v["substatus"], "regressed");
    assert!(v["activity"].as_array().unwrap().iter().any(|a| a["type"] == "set_regression"));
    let (_, v) = t.api("GET", &format!("{ISSUES}?query=is:regressed"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 1);

    // Short ids work as issue ids.
    let short = t.api("GET", &path, None).await.1["shortId"].as_str().unwrap().to_string();
    let (s, v) = t.api("GET", &format!("/api/0/organizations/studio/issues/{short}/"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["id"], id.to_string());
}

#[tokio::test]
async fn resolve_in_release_and_ignore() {
    let t = loaded().await;
    let id = t.query_i64("SELECT id FROM issues WHERE title LIKE 'System.NullReferenceException%'");
    let path = format!("/api/0/organizations/studio/issues/{id}/");
    let (_, v) = t.api("PUT", &path, Some(json!({"status": "resolved", "statusDetails": {"inNextRelease": true}}))).await;
    assert_eq!(v["statusDetails"]["inNextRelease"], true);
    // An event from the same release does not reopen it.
    let raw = String::from_utf8(fixture("crashlab-mac/nullref.envelope")).unwrap();
    let again = raw.replace(&envelope_event_id(raw.as_bytes()), "11111111111111111111111111111111");
    t.send_envelope(again.into_bytes()).await;
    t.drain().await;
    assert_eq!(t.api("GET", &path, None).await.1["status"], "resolved");

    // Ignore until 2 more events.
    let caught = t.query_i64("SELECT id FROM issues WHERE title LIKE 'System.IO.DirectoryNotFoundException%'");
    let (s, v) = t
        .api("PUT", &format!("{ISSUES}?id={caught}"), Some(json!({"status": "ignored", "statusDetails": {"ignoreCount": 2}})))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.api("GET", &format!("{ISSUES}?query=is:ignored"), None).await;
    assert_eq!(v[0]["statusDetails"]["ignoreCount"], 2);
}

#[tokio::test]
async fn merge_moves_events() {
    let t = loaded().await;
    let a = t.query_i64("SELECT id FROM issues WHERE title LIKE 'System.NullReferenceException%'");
    let b = t.query_i64("SELECT id FROM issues WHERE title LIKE 'System.IO.%'");
    let (s, v) = t.api("PUT", &format!("{ISSUES}?id={a}&id={b}"), Some(json!({"merge": 1}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let parent: i64 = v["merge"]["parent"].as_str().unwrap().parse().unwrap();
    assert_eq!(t.query_i64(&format!("SELECT COUNT(*) FROM events WHERE issue_id = {parent}")), 2);
    let (_, v) = t.api("GET", ISSUES, None).await;
    assert_eq!(v.as_array().unwrap().len(), 4);
    // The merged issue's id now answers with the parent.
    let child = if parent == a { b } else { a };
    let (_, v) = t.api("GET", &format!("/api/0/organizations/studio/issues/{child}/"), None).await;
    assert_eq!(v["id"], parent.to_string());
}

#[tokio::test]
async fn event_detail_has_sentry_entries() {
    let t = loaded().await;
    let raw = fixture("crashlab-mac/exception.envelope");
    let eid = envelope_event_id(&raw);
    let (s, v) = t.api("GET", &format!("/api/0/projects/studio/my-game/events/{eid}/"), None).await;
    assert_eq!(s, StatusCode::OK);
    let exc = v["entries"].as_array().unwrap().iter().find(|e| e["type"] == "exception").unwrap();
    let frame = &exc["data"]["values"][0]["stacktrace"]["frames"][2];
    assert_eq!(frame["filename"], "Inventory.cs");
    assert_eq!(frame["lineno"], 19);
    assert!(v["entries"].as_array().unwrap().iter().any(|e| e["type"] == "breadcrumbs"));
    assert!(v["tags"].as_array().unwrap().iter().any(|t| t["key"] == "os.name" && t["value"] == "macOS"));

    let issue = v["groupID"].as_str().unwrap().to_string();
    let (_, latest) = t.api("GET", &format!("/api/0/organizations/studio/issues/{issue}/events/latest/"), None).await;
    assert_eq!(latest["eventID"], eid);
    let (_, tags) = t.api("GET", &format!("/api/0/organizations/studio/issues/{issue}/tags/"), None).await;
    assert!(tags.as_array().unwrap().iter().any(|t| t["key"] == "environment" && t["topValues"][0]["value"] == "playtest"));
    let (_, hashes) = t.api("GET", &format!("/api/0/organizations/studio/issues/{issue}/hashes/"), None).await;
    assert!(!hashes.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn release_health_from_sessions() {
    let t = loaded().await;
    let (s, v) = t.api("GET", "/api/0/projects/studio/my-game/releases/crashlab@1.0.0/health/", None).await;
    assert_eq!(s, StatusCode::OK);
    // session-start (abnormal), caught's errored session, anr's crashed session.
    assert_eq!(v["sessions"], 3, "{v}");
    assert_eq!(v["crashed"], 1);
    assert_eq!(v["abnormal"], 1);
    let (_, list) = t.api("GET", "/api/0/projects/studio/my-game/releases/", None).await;
    assert_eq!(list[0]["projects"][0]["healthData"]["sessions"], 3);
}

#[tokio::test]
async fn dsn_keys_and_rate_limit_settings() {
    let t = TestApp::new();
    let (s, v) = t.api("GET", "/api/0/projects/studio/my-game/keys/", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v[0]["dsn"]["public"].as_str().unwrap().contains("@flightbox.test/"));
    let kid = v[0]["id"].as_str().unwrap().to_string();
    let (s, v) = t
        .api("PUT", &format!("/api/0/projects/studio/my-game/keys/{kid}/"), Some(json!({"rateLimit": {"count": 100, "window": 60}})))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["rateLimit"]["count"], 100);
    let (s, v) = t
        .api("PUT", "/api/0/projects/studio/my-game/", Some(json!({"minidumpRetentionDays": 7, "settings": {"spike_protection": {"floor": 50}}})))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["minidumpRetentionDays"], 7);
    let (s, _) = t.api("PUT", "/api/0/projects/studio/my-game/", Some(json!({"settings": {"nope": 1}}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn overview_and_events() {
    let t = loaded().await;
    let (s, v) = t.api("GET", "/api/0/projects/studio/my-game/overview/?statsPeriod=24h&environment=playtest", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["newIssues"], 5);
    assert_eq!(v["unresolvedIssues"], 5);
    assert_eq!(v["usersAffected"], 1);
    let total: i64 = v["events"].as_array().unwrap().iter().map(|p| p[1].as_i64().unwrap()).sum();
    assert_eq!(total, 5, "{v}");
    assert_eq!(v["releases"][0]["version"], "crashlab@1.0.0");
    let (_, events) = t.api("GET", "/api/0/projects/studio/my-game/events/?limit=2", None).await;
    assert_eq!(events.as_array().unwrap().len(), 2);
    assert!(events[0]["shortId"].as_str().unwrap().starts_with("MY-GAME-"));
}

#[tokio::test]
async fn unknown_api_paths_are_json_404_and_others_serve_the_app() {
    let t = TestApp::new();
    let (s, v) = t.api("GET", "/api/0/nope/", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(v["detail"].is_string(), "an API client gets JSON, not the web app");
    let req = axum::http::Request::get("/studio/my-game/issues").body(axum::body::Body::empty()).unwrap();
    let (s, h, _) = t.request(req).await;
    // With the UI built (web/dist) this is index.html; without it, a 404 that says so.
    assert!(s == StatusCode::OK || s == StatusCode::NOT_FOUND);
    if s == StatusCode::OK {
        assert!(h.get("content-type").unwrap().to_str().unwrap().starts_with("text/html"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn overview_lists_the_newest_release_first() {
    let t = TestApp::new();
    // Created within the same second, as a build script does: creation order decides.
    for v in ["my-game@1.0.0", "my-game@1.1.0"] {
        let (s, _) = t.api("POST", "/api/0/organizations/studio/releases/", Some(json!({"version": v, "projects": ["my-game"]}))).await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let (_, v) = t.api("GET", "/api/0/projects/studio/my-game/overview/?statsPeriod=24h", None).await;
    let versions: Vec<&str> = v["releases"].as_array().unwrap().iter().map(|r| r["version"].as_str().unwrap()).collect();
    assert_eq!(versions, vec!["my-game@1.1.0", "my-game@1.0.0"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn release_adoption_over_the_last_day() {
    let t = TestApp::new();
    let now = flightbox::process::normalize::iso_ms(flightbox::db::now_ms());
    // The build script creates the releases (sentry-cli releases new).
    for v in ["g@1.0", "g@1.1"] {
        t.api("POST", "/api/0/organizations/studio/releases/", Some(json!({"version": v, "projects": ["my-game"]}))).await;
    }
    // Three players: two on 1.1 (three sessions), one still on 1.0.
    for (sid, did, rel) in [("s1", "p1", "g@1.1"), ("s2", "p1", "g@1.1"), ("s3", "p2", "g@1.1"), ("s4", "p3", "g@1.0")] {
        let payload = json!({"sid": sid, "did": did, "started": now, "timestamp": now, "status": "exited", "errors": 0, "attrs": {"release": rel, "environment": "production"}});
        t.send_envelope(format!("{{}}\n{{\"type\":\"session\"}}\n{payload}\n").into_bytes()).await;
    }
    t.drain().await;
    let (_, v) = t.api("GET", "/api/0/projects/studio/my-game/releases/g@1.1/health/", None).await;
    assert_eq!((v["totalSessions24h"].clone(), v["totalProjectSessions24h"].clone()), (json!(3), json!(4)));
    assert_eq!((v["totalUsers24h"].clone(), v["totalProjectUsers24h"].clone()), (json!(2), json!(3)));
    assert!((v["sessionsAdoption"].as_f64().unwrap() - 75.0).abs() < 1e-9, "{v}");
    assert!((v["adoption"].as_f64().unwrap() - 66.666).abs() < 0.01, "{v}");
    let (_, list) = t.api("GET", "/api/0/projects/studio/my-game/releases/?statsPeriod=24h", None).await;
    let old = list.as_array().unwrap().iter().find(|r| r["version"] == "g@1.0").unwrap();
    assert!((old["projects"][0]["healthData"]["sessionsAdoption"].as_f64().unwrap() - 25.0).abs() < 1e-9);
}

#[tokio::test(flavor = "multi_thread")]
async fn project_tags_for_search_autocomplete() {
    let t = TestApp::new();
    for f in ["exception", "nullref", "anr"] {
        t.send_envelope(fixture(&format!("crashlab-mac/{f}.envelope"))).await;
    }
    t.drain().await;
    let (s, keys) = t.api("GET", "/api/0/projects/studio/my-game/tags/", None).await;
    assert_eq!(s, StatusCode::OK);
    let os = keys.as_array().unwrap().iter().find(|k| k["key"] == "os.name").expect("os.name is a key");
    assert_eq!(os["uniqueValues"], 1);
    assert_eq!(os["totalValues"], 3);
    let (_, vals) = t.api("GET", "/api/0/projects/studio/my-game/tags/os.name/values/?query=MAC", None).await;
    assert_eq!(vals[0]["value"], "macOS");
    assert_eq!(vals[0]["count"], 3);
    let (_, none) = t.api("GET", "/api/0/projects/studio/my-game/tags/os.name/values/?query=windows", None).await;
    assert_eq!(none, json!([]));
}
