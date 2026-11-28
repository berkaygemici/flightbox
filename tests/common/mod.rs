#![allow(dead_code)]
//! Test harness: a flightbox app on a temporary data directory, driven through its HTTP router.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use flightbox::app::{App, Config};

pub const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

pub struct TestApp {
    pub app: Arc<App>,
    pub dir: PathBuf,
    pub project_id: i64,
    pub public_key: String,
    pub user_token: String,
    pub org_token: String,
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}/{path}")).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

/// An envelope fixture with its event timestamp moved to now. Time windows (alert frequency,
/// overview periods) count events by their own timestamp, so a fixture's capture time would fall
/// out of them hours or a day later. The replacement keeps the length, so item length headers
/// stay valid. Envelopes without an event are returned unchanged.
pub fn fresh_fixture(path: &str) -> Vec<u8> {
    let raw = String::from_utf8(fixture(path)).unwrap();
    let mut lines = raw.split('\n').skip(1);
    let mut ts = None;
    while let Some(header) = lines.next() {
        let Ok(h) = serde_json::from_str::<Value>(header) else { break };
        let payload = lines.next().unwrap_or_default();
        if h["type"] == "event" {
            let v: Value = serde_json::from_str(payload).unwrap();
            ts = v["timestamp"].as_str().map(|t| t[..19].to_string());
            break;
        }
    }
    let Some(ts) = ts else { return raw.into_bytes() };
    let now = time::OffsetDateTime::now_utc()
        .format(time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"))
        .unwrap();
    raw.replace(&format!("\"timestamp\":\"{ts}"), &format!("\"timestamp\":\"{now}")).into_bytes()
}

impl TestApp {
    pub fn new() -> TestApp {
        Self::with_config(|_| {})
    }

    pub fn with_config(f: impl FnOnce(&mut Config)) -> TestApp {
        let dir = std::env::temp_dir().join(format!("flightbox-test-{}", uuid::Uuid::new_v4().simple()));
        let mut config = Config::for_tests(dir.clone());
        config.public_url = Some("http://flightbox.test".into());
        f(&mut config);
        let app = App::open(config).unwrap();
        let out = flightbox::api::bootstrap::init(&app.db, "sefik-studios", "dude-trust-me", Some("dev@example.com"), Some("pw"), Some("http://flightbox.test")).unwrap();
        let dsn = out["dsn"].as_str().unwrap();
        let public_key = dsn.split("://").nth(1).unwrap().split('@').next().unwrap().to_string();
        TestApp {
            app,
            dir,
            project_id: out["project_id"].as_i64().unwrap(),
            public_key,
            user_token: out["user_token"].as_str().unwrap().to_string(),
            org_token: out["org_token"].as_str().unwrap().to_string(),
        }
    }

    pub async fn request(&self, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let router = flightbox::server::router(self.app.clone());
        let resp = router.oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = resp.into_body().collect().await.unwrap().to_bytes().to_vec();
        (status, headers, body)
    }

    /// Sends an envelope the way sentry-dotnet does (X-Sentry-Auth header).
    pub async fn send_envelope(&self, body: Vec<u8>) -> (StatusCode, Value) {
        let req = Request::post(format!("/api/{}/envelope/", self.project_id))
            .header("x-sentry-auth", format!("Sentry sentry_version=7, sentry_client=sentry.dotnet.unity/4.8.0, sentry_key={}", self.public_key))
            .header("content-type", "application/x-sentry-envelope")
            .body(Body::from(body))
            .unwrap();
        let (status, _, body) = self.request(req).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    pub async fn api(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.api_with_token(method, path, body, &self.user_token.clone()).await
    }

    pub async fn api_with_token(&self, method: &str, path: &str, body: Option<Value>, token: &str) -> (StatusCode, Value) {
        let mut b = Request::builder().method(method).uri(path).header("authorization", format!("Bearer {token}"));
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let (status, _, bytes) = self.request(b.body(body).unwrap()).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    pub async fn drain(&self) -> usize {
        flightbox::worker::drain(&self.app).await.unwrap()
    }

    pub fn query_i64(&self, sql: &str) -> i64 {
        self.app.db.lock().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    pub fn query_str(&self, sql: &str) -> String {
        self.app.db.lock().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    pub fn event_json(&self, event_id: &str) -> Value {
        let blob: Vec<u8> = self
            .app
            .db
            .lock()
            .query_row("SELECT data FROM events WHERE event_id = ?", [event_id], |r| r.get(0))
            .unwrap();
        flightbox::db::unpack(&blob).unwrap()
    }

    pub fn store_pdb(&self) {
        let pdb = fixture("crashlab-mac/Assembly-CSharp.pdb");
        self.app.processor.store.store(&pdb, Some("Assembly-CSharp.pdb")).unwrap();
    }
}

/// The event id of a fixture envelope (dashes removed).
pub fn envelope_event_id(raw: &[u8]) -> String {
    let line = raw.split(|b| *b == b'\n').next().unwrap();
    let v: Value = serde_json::from_slice(line).unwrap();
    v["event_id"].as_str().unwrap().replace('-', "")
}
