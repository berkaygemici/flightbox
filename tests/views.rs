//! Saved issue searches in the shape of Sentry's issue views (group-search-views).

mod common;

use axum::http::StatusCode;
use common::{TestApp, fixture};
use serde_json::{Value, json};

const VIEWS: &str = "/api/0/organizations/studio/group-search-views/";

fn names(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap().to_string()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_views() {
    let t = TestApp::new();
    for f in ["exception", "nullref"] {
        t.send_envelope(fixture(&format!("crashlab-mac/{f}.envelope"))).await;
    }
    t.drain().await;
    let pid = t.query_i64("SELECT id FROM projects WHERE slug = 'my-game'");
    let (s, member) = t.api("POST", "/api/0/organizations/studio/members/", Some(json!({"email": "deniz@studio.test", "name": "Deniz", "password": "long enough pw"}))).await;
    assert_eq!(s, StatusCode::CREATED);
    let uid: i64 = member["id"].as_str().unwrap().parse().unwrap();
    let deniz = flightbox::api::tokens::create_token(&t.app.db.lock(), Some(uid), "member", flightbox::api::users::scopes_for(false)).unwrap();

    // The admin saves a view and stars it.
    let (s, crashes) = t
        .api("POST", VIEWS, Some(json!({"name": "Null refs", "query": "is:unresolved NullReferenceException", "querySort": "freq", "projects": [pid], "environments": ["playtest"], "starred": true})))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{crashes}");
    assert_eq!(crashes["querySort"], "freq");
    assert_eq!(crashes["projects"], json!([pid.to_string()]));
    assert_eq!(crashes["environments"], json!(["playtest"]));
    assert_eq!(crashes["createdBy"]["email"], "dev@example.com");
    assert_eq!((crashes["starred"].clone(), crashes["stars"].clone()), (json!(true), json!(1)));

    // The query is the issue list's: it finds the right issue.
    let q = crashes["query"].as_str().unwrap();
    let (_, issues) = t.api("GET", &format!("/api/0/projects/studio/my-game/issues/?query={}&sort=freq", urlencode(q)), None).await;
    let titles: Vec<&str> = issues.as_array().unwrap().iter().map(|i| i["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["System.NullReferenceException: Object reference not set to an instance of an object"]);

    // A member sees the organization's views but has starred none.
    let (_, list) = t.api_with_token("GET", VIEWS, None, &deniz).await;
    assert_eq!(names(&list), ["Null refs"]);
    assert_eq!(list[0]["starred"], false);
    let (_, mine) = t.api_with_token("GET", &format!("{VIEWS}starred/"), None, &deniz).await;
    assert_eq!(mine, json!([]));

    // Deniz saves two of their own and orders their stars.
    let (_, a) = t.api_with_token("POST", VIEWS, Some(json!({"name": "Apphangs", "query": "AppHang", "starred": true})), &deniz).await;
    let (_, b) = t.api_with_token("POST", VIEWS, Some(json!({"name": "Crashes", "query": "is:crash", "starred": true})), &deniz).await;
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    let (s, _) = t.api_with_token("POST", &format!("{VIEWS}{}/starred/", id(&crashes)), Some(json!({"starred": true, "position": 0})), &deniz).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, mine) = t.api_with_token("GET", &format!("{VIEWS}starred/"), None, &deniz).await;
    assert_eq!(names(&mine), ["Null refs", "Apphangs", "Crashes"]);
    t.api_with_token("POST", &format!("{VIEWS}{}/starred/", id(&a)), Some(json!({"starred": false})), &deniz).await;
    let (_, mine) = t.api_with_token("GET", &format!("{VIEWS}starred/"), None, &deniz).await;
    assert_eq!(names(&mine), ["Null refs", "Crashes"]);
    // Starred first, then by name; search covers names and queries.
    let (_, list) = t.api_with_token("GET", VIEWS, None, &deniz).await;
    assert_eq!(names(&list), ["Null refs", "Crashes", "Apphangs"]);
    let (_, found) = t.api_with_token("GET", &format!("{VIEWS}?query=is%3Acrash"), None, &deniz).await;
    assert_eq!(names(&found), ["Crashes"]);
    let (_, ns) = t.api("GET", &format!("{VIEWS}{}/", id(&crashes)), None).await;
    assert_eq!(ns["stars"], 2);

    // Only the creator (or an admin) changes or deletes a view.
    let (s, _) = t.api_with_token("PUT", &format!("{VIEWS}{}/", id(&crashes)), Some(json!({"name": "mine now", "query": ""})), &deniz).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = t.api_with_token("DELETE", &format!("{VIEWS}{}/", id(&crashes)), None, &deniz).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, upd) = t.api_with_token("PUT", &format!("{VIEWS}{}/", id(&b)), Some(json!({"name": "Native crashes", "query": "is:crash is:unresolved", "querySort": "user"})), &deniz).await;
    assert_eq!(s, StatusCode::OK, "{upd}");
    assert_eq!((upd["name"].clone(), upd["starred"].clone()), (json!("Native crashes"), json!(true)));
    let (s, _) = t.api("DELETE", &format!("{VIEWS}{}/", id(&a)), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "an admin may delete anyone's view");

    // Bad input.
    for bad in [json!({"name": "", "query": "x"}), json!({"name": "x", "query": "is:bogus"}), json!({"name": "x", "querySort": "random"}), json!({"name": "x", "projects": [9999]})] {
        let (s, v) = t.api("POST", VIEWS, Some(bad.clone())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad} -> {v}");
    }
    let (s, _) = t.api("POST", &format!("{VIEWS}{}/starred/", id(&b)), Some(json!({"starred": false, "position": 1}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // Deleting a view removes it from everyone's stars.
    t.api("DELETE", &format!("{VIEWS}{}/", id(&crashes)), None).await;
    let (_, mine) = t.api_with_token("GET", &format!("{VIEWS}starred/"), None, &deniz).await;
    assert_eq!(names(&mine), ["Native crashes"]);
}

fn urlencode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
