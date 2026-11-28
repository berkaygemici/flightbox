//! First-run setup from the browser: only with the server's one-time token, only once.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use flightbox::app::{App, Config};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn fresh() -> Arc<App> {
    let dir = std::env::temp_dir().join(format!("flightbox-setup-{}", uuid::Uuid::new_v4().simple()));
    let mut config = Config::for_tests(dir);
    config.public_url = Some("http://flightbox.test".into());
    App::open(config).unwrap()
}

async fn call(app: &Arc<App>, method: &str, path: &str, body: Option<Value>, cookie: Option<&str>) -> (StatusCode, Option<String>, Value) {
    let mut b = Request::builder().method(method).uri(path).header("content-type", "application/json");
    if let Some(c) = cookie {
        b = b.header("cookie", c);
    }
    let resp = flightbox::server::router(app.clone())
        .oneshot(b.body(body.map(|v| Body::from(v.to_string())).unwrap_or_else(Body::empty)).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let cookie = resp.headers().get("set-cookie").map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, cookie, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn body(token: &str) -> Value {
    json!({"token": token, "name": "Ayşe", "email": "Ayse@Studio.test", "password": "correct horse battery",
           "organization": "Şefik Stüdyo", "project": "Dude Game: Gölge", "platform": "unity"})
}

#[tokio::test(flavor = "multi_thread")]
async fn first_account_needs_the_logged_token_and_happens_once() {
    let app = fresh();
    let token = app.setup_token.lock().unwrap().clone().expect("a fresh server has a setup token");

    let (s, _, v) = call(&app, "GET", "/api/0/setup/", None, None).await;
    assert_eq!((s, v["needed"].clone()), (StatusCode::OK, json!(true)));

    // Without the token, or with a wrong one, nothing is created.
    let (s, _, _) = call(&app, "POST", "/api/0/setup/", Some(body("")), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = call(&app, "POST", "/api/0/setup/", Some(body(&"0".repeat(token.len()))), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, v) = call(&app, "POST", "/api/0/setup/", Some(json!({"token": token, "email": "a@b.c", "password": "short", "organization": "x", "project": "y"})), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");

    let (s, cookie, v) = call(&app, "POST", "/api/0/setup/", Some(body(&token)), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // Turkish letters fold to ASCII in slugs; the names keep them.
    assert_eq!(v["organization"]["slug"], "sefik-studyo");
    assert_eq!(v["project"]["slug"], "dude-game-golge");
    assert_eq!(v["user"]["email"], "ayse@studio.test");
    assert_eq!(v["user"]["isAdmin"], true);

    // The answer signs the browser in: the session sees the new project and its DSN.
    let cookie = cookie.expect("a session cookie");
    let (s, _, projects) = call(&app, "GET", "/api/0/organizations/sefik-studyo/projects/", None, Some(&cookie)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(projects[0]["name"], "Dude Game: Gölge");
    assert_eq!(projects[0]["platform"], "unity");
    let (_, _, keys) = call(&app, "GET", "/api/0/projects/sefik-studyo/dude-game-golge/keys/", None, Some(&cookie)).await;
    assert!(keys[0]["dsn"]["public"].as_str().unwrap().starts_with("http://"));

    // Once done, the link is spent and setup is closed.
    assert!(app.setup_token.lock().unwrap().is_none());
    let (_, _, v) = call(&app, "GET", "/api/0/setup/", None, None).await;
    assert_eq!(v["needed"], json!(false));
    let (s, _, _) = call(&app, "POST", "/api/0/setup/", Some(body(&token)), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_setup_once_an_account_exists() {
    let app = fresh();
    let token = app.setup_token.lock().unwrap().clone().unwrap();
    // An admin created with `flightbox init` while the server runs closes setup too.
    flightbox::api::bootstrap::init(&app.db, "studio", "my-game", Some("dev@example.com"), Some("pw"), None).unwrap();
    let (s, _, v) = call(&app, "POST", "/api/0/setup/", Some(body(&token)), None).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
}
