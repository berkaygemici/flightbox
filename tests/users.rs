//! Login, sessions, members and tokens.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::TestApp;
use serde_json::{Value, json};

async fn login(t: &TestApp, email: &str, password: &str) -> (StatusCode, Option<String>) {
    let req = Request::post("/api/0/auth/login/")
        .header("content-type", "application/json")
        .body(Body::from(json!({"email": email, "password": password}).to_string()))
        .unwrap();
    let (s, h, _) = t.request(req).await;
    let cookie = h.get("set-cookie").map(|c| c.to_str().unwrap().split(';').next().unwrap().to_string());
    (s, cookie)
}

async fn with_cookie(t: &TestApp, method: &str, path: &str, cookie: &str, origin: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path).header("cookie", cookie).header("host", "flightbox.test");
    if let Some(o) = origin {
        b = b.header("origin", o);
    }
    let body = match body {
        Some(v) => {
            b = b.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let (s, _, bytes) = t.request(b.body(body).unwrap()).await;
    (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn login_session_and_csrf() {
    let t = TestApp::new();
    let (s, _) = login(&t, "dev@example.com", "wrong").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, cookie) = login(&t, "DEV@example.com", "pw").await;
    assert_eq!(s, StatusCode::OK);
    let cookie = cookie.unwrap();
    assert!(cookie.starts_with("flightbox_session="));

    let (s, me) = with_cookie(&t, "GET", "/api/0/users/me/", &cookie, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(me["user"]["email"], "dev@example.com");
    assert_eq!(me["user"]["isAdmin"], true);

    // A change through the cookie needs a same-site Origin.
    let rules = "/api/0/projects/sefik-studios/dude-trust-me/";
    let (s, _) = with_cookie(&t, "PUT", rules, &cookie, Some("https://evil.example"), Some(json!({"name": "x"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = with_cookie(&t, "PUT", rules, &cookie, None, Some(json!({"name": "x"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = with_cookie(&t, "PUT", rules, &cookie, Some("http://flightbox.test"), Some(json!({"name": "Dude Trust Me"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let (s, _) = with_cookie(&t, "POST", "/api/0/auth/logout/", &cookie, Some("http://flightbox.test"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = with_cookie(&t, "GET", "/api/0/users/me/", &cookie, None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn members_and_scopes() {
    let t = TestApp::new();
    let members = "/api/0/organizations/sefik-studios/members/";
    let (s, _) = t.api("POST", members, Some(json!({"email": "umut@example.com", "password": "short"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, m) = t.api("POST", members, Some(json!({"email": "Umut@Example.com", "password": "a long password"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{m}");
    assert_eq!(m["isAdmin"], false);
    let (s, _) = t.api("POST", members, Some(json!({"email": "umut@example.com"}))).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // A member can read and triage, not administer.
    let (_, cookie) = login(&t, "umut@example.com", "a long password").await;
    let cookie = cookie.unwrap();
    let (s, _) = with_cookie(&t, "GET", "/api/0/projects/sefik-studios/dude-trust-me/issues/", &cookie, None, None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = with_cookie(&t, "POST", members, &cookie, Some("http://flightbox.test"), Some(json!({"email": "x@example.com"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = with_cookie(&t, "GET", "/api/0/projects/sefik-studios/dude-trust-me/keys/", &cookie, None, None).await;
    assert_eq!(s, StatusCode::OK, "members may read the DSN");

    // Personal tokens: only scopes the caller has; shown once; revocable.
    let (s, tok) = t.api("POST", "/api/0/api-tokens/", Some(json!({"name": "ci", "scopes": ["project:releases", "org:read"]}))).await;
    assert_eq!(s, StatusCode::CREATED);
    let raw = tok["token"].as_str().unwrap().to_string();
    let (s, _) = t.api_with_token("GET", "/api/0/", None, &raw).await;
    assert_eq!(s, StatusCode::OK);
    let (_, list) = t.api("GET", "/api/0/api-tokens/", None).await;
    assert!(list.as_array().unwrap().iter().all(|t| t.get("token").is_none()));
    let id = tok["id"].as_str().unwrap();
    let (s, _) = t.api("DELETE", &format!("/api/0/api-tokens/{id}/"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = t.api_with_token("GET", "/api/0/", None, &raw).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Org token for the build machine carries the server URL.
    let (s, v) = t.api("POST", "/api/0/organizations/sefik-studios/org-auth-tokens/", Some(json!({"name": "build"}))).await;
    assert_eq!(s, StatusCode::CREATED);
    assert!(v["token"].as_str().unwrap().starts_with("sntrys_"));
}
