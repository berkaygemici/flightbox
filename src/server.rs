//! HTTP server: the Sentry ingest endpoints and the API.
//!
//! Ingest only authenticates, rate-limits, writes the (decoded) envelope to the spool directory
//! and queues it; the worker does the rest. Responses follow Relay: `{"id": "<event id>"}` for
//! envelopes and events, the hyphenated event id as text for minidumps.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::app::App;
use crate::auth;
use crate::db::{KeyRow, key_by_public_key, now_ms, project_by_id};
use crate::decode;
use crate::envelope::{Envelope, Item};
use crate::process::{FormPart, minidump_upload_to_envelope};
use crate::ratelimit::{Limited, SpikeSettings};
use crate::worker::enqueue;

pub type AppState = Arc<App>;

pub fn router(app: AppState) -> Router {
    let max = app.config.max_envelope_bytes;
    // Bodies are read into memory; bounding how many large ones are in flight bounds memory.
    // A crash wave (a bad patch on thousands of machines) queues instead of exhausting the box;
    // crashpad and the SDKs retry.
    let minidumps = Router::new()
        .route("/api/{project_id}/minidump/", post(minidump_endpoint))
        .route("/api/{project_id}/minidump", post(minidump_endpoint))
        .layer(tower::limit::ConcurrencyLimitLayer::new(4));
    let ingest = Router::new()
        .route("/api/{project_id}/envelope/", post(envelope_endpoint))
        .route("/api/{project_id}/envelope", post(envelope_endpoint))
        .route("/api/{project_id}/store/", post(store_endpoint))
        .route("/api/{project_id}/store", post(store_endpoint))
        .layer(tower::limit::ConcurrencyLimitLayer::new(16))
        .merge(minidumps)
        .route("/health", get(|| async { "ok" }));
    ingest
        .merge(crate::api::router())
        .merge(crate::mcp::router())
        .fallback(crate::web::serve)
        .layer(axum::extract::DefaultBodyLimit::max(max))
        .with_state(app)
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub detail: String,
    pub headers: Vec<(header::HeaderName, String)>,
}

impl ApiError {
    pub fn new(status: StatusCode, detail: impl ToString) -> Self {
        ApiError {
            status,
            detail: detail.to_string(),
            headers: Vec::new(),
        }
    }
    pub fn bad_request(e: impl ToString) -> Self {
        Self::new(StatusCode::BAD_REQUEST, e)
    }
    pub fn not_found(e: impl ToString) -> Self {
        Self::new(StatusCode::NOT_FOUND, e)
    }
    pub fn forbidden(e: impl ToString) -> Self {
        Self::new(StatusCode::FORBIDDEN, e)
    }
    pub fn unauthorized(e: impl ToString) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, e)
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!("internal error: {e:#}");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        anyhow::Error::from(e).into()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut resp = (self.status, axum::Json(json!({ "detail": self.detail }))).into_response();
        for (k, v) in self.headers {
            if let Ok(v) = HeaderValue::from_str(&v) {
                resp.headers_mut().insert(k, v);
            }
        }
        resp
    }
}

fn rate_limited(l: &Limited) -> ApiError {
    let mut e = ApiError::new(StatusCode::TOO_MANY_REQUESTS, "event submission rejected with_reason: rate limited");
    e.headers.push((header::RETRY_AFTER, l.retry_after.to_string()));
    e.headers.push((header::HeaderName::from_static("x-sentry-rate-limits"), l.header()));
    e
}

/// Capture, decode and authenticate an ingest request.
struct Incoming {
    key: KeyRow,
    project: crate::db::ProjectRow,
    body: Vec<u8>,
}

async fn incoming(
    app: &App,
    project_path: &str,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Bytes,
    envelope_dsn: impl FnOnce(&[u8]) -> Option<String>,
) -> Result<Incoming, ApiError> {
    if let Some(c) = &app.capture
        && let Err(e) = c.write(method, uri, headers, &body)
    {
        tracing::warn!("capture failed: {e}");
    }
    let encoding = headers.get(header::CONTENT_ENCODING).and_then(|v| v.to_str().ok());
    let body = decode::decode_body(encoding, body.to_vec(), app.config.max_envelope_bytes).map_err(|e| match e {
        decode::DecodeError::TooLarge(_) => ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, e),
        e => ApiError::bad_request(e),
    })?;
    let public_key = match auth::from_request(headers, uri.query()) {
        Ok(a) => a.public_key,
        Err(auth::AuthError::Missing) => {
            let dsn = envelope_dsn(&body).ok_or_else(|| ApiError::unauthorized("missing authorization information"))?;
            auth::parse_dsn(&dsn).map_err(ApiError::unauthorized)?.public_key
        }
        Err(e) => return Err(ApiError::unauthorized(e)),
    };
    let pk = public_key.clone();
    let (key, project) = app
        .db
        .call(move |c| {
            let Some(key) = key_by_public_key(c, &pk)? else { return Ok(None) };
            let project = project_by_id(c, key.project_id)?;
            Ok(project.map(|p| (key, p)))
        })
        .await?
        .ok_or_else(|| ApiError::forbidden("event submission rejected with_reason: ProjectId"))?;
    if project_path.parse::<i64>().ok() != Some(project.id) {
        return Err(ApiError::bad_request("project id in the URL does not match the DSN"));
    }
    Ok(Incoming { key, project, body })
}

/// Applies the event rate limits when the envelope carries an event (or a minidump).
fn check_limits(app: &App, inc: &Incoming, has_event: bool) -> Option<Limited> {
    if !has_event {
        return None;
    }
    let key_limit = match (inc.key.rate_limit_count, inc.key.rate_limit_window) {
        (Some(c), Some(w)) if c > 0 && w > 0 => Some((c as u64, w as u64)),
        _ => None,
    };
    app.limiter.check_event(
        inc.key.key_id,
        key_limit,
        inc.project.id,
        SpikeSettings::from_project_settings(&inc.project.settings),
        crate::db::now_s() as u64,
    )
}

/// Writes the envelope to the spool and queues it for the worker.
async fn spool(app: &App, project_id: i64, env: &Envelope, received_ms: i64) -> Result<(), ApiError> {
    let path = app.spool_dir().join(format!("{}.envelope", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&path, env.to_vec()).await.map_err(anyhow::Error::from)?;
    enqueue(app, "envelope", Some(project_id), json!({ "received_ms": received_ms }), Some(path.to_string_lossy().to_string())).await?;
    Ok(())
}

fn envelope_header_dsn(body: &[u8]) -> Option<String> {
    let line = body.split(|b| *b == b'\n').next()?;
    let v: Value = serde_json::from_slice(line).ok()?;
    v.get("dsn").and_then(Value::as_str).map(str::to_string)
}

async fn envelope_endpoint(
    State(app): State<AppState>,
    Path(project_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let received = now_ms();
    let inc = incoming(&app, &project_id, &method, &uri, &headers, body, envelope_header_dsn).await?;
    if inc.body.is_empty() {
        return Err(ApiError::bad_request("empty body"));
    }
    let env = Envelope::parse(Bytes::from(inc.body.clone())).map_err(ApiError::bad_request)?;
    let event_id = env.event_id().map(str::to_string);
    let has_event = env.items.iter().any(|i| matches!(i.ty(), "event" | "security") || i.attachment_type() == "event.minidump");
    if let Some(limit) = check_limits(&app, &inc, has_event) {
        app.processor.record_outcome(inc.project.id, received, "error", "rate_limited", limit.reason, 1).await?;
        return Err(rate_limited(&limit));
    }
    // Item types that are never stored are dropped here, before they cost disk and a job.
    let mut env = env;
    env.items.retain(|i| !matches!(i.ty(), "transaction" | "profile" | "profile_chunk" | "replay_event" | "replay_recording" | "replay_video" | "span" | "log" | "otel_log" | "trace_metric" | "statsd" | "metric_buckets" | "check_in"));
    if !env.items.is_empty() {
        spool(&app, inc.project.id, &env, received).await?;
    }
    Ok(axum::Json(json!({ "id": event_id })).into_response())
}

async fn store_endpoint(
    State(app): State<AppState>,
    Path(project_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let received = now_ms();
    let is_envelope = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.starts_with("application/x-sentry-envelope"));
    if is_envelope {
        return envelope_endpoint(State(app), Path(project_id), method, uri, headers, body).await;
    }
    let inc = incoming(&app, &project_id, &method, &uri, &headers, body, |_| None).await?;
    if inc.body.len() > app.config.max_event_bytes {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "event too large"));
    }
    let mut event: Value = serde_json::from_slice(&inc.body).map_err(ApiError::bad_request)?;
    let event_id = event
        .get("event_id")
        .and_then(Value::as_str)
        .and_then(crate::process::normalize::normalize_event_id)
        .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
    event["event_id"] = json!(event_id);
    if let Some(limit) = check_limits(&app, &inc, true) {
        app.processor.record_outcome(inc.project.id, received, "error", "rate_limited", limit.reason, 1).await?;
        return Err(rate_limited(&limit));
    }
    let mut h = serde_json::Map::new();
    h.insert("event_id".into(), json!(event_id));
    let mut env = Envelope::new(h);
    env.items.push(Item::new("event", serde_json::to_vec(&event).map_err(anyhow::Error::from)?));
    spool(&app, inc.project.id, &env, received).await?;
    Ok(axum::Json(json!({ "id": event_id })).into_response())
}

async fn parse_multipart(content_type: &str, body: Vec<u8>) -> Result<Vec<FormPart>, ApiError> {
    let boundary = multer::parse_boundary(content_type).map_err(ApiError::bad_request)?;
    let stream = futures_util::stream::once(async move { Ok::<_, std::io::Error>(Bytes::from(body)) });
    let mut mp = multer::Multipart::new(stream, boundary);
    let mut parts = Vec::new();
    while let Some(field) = mp.next_field().await.map_err(ApiError::bad_request)? {
        let name = field.name().unwrap_or("").to_string();
        let filename = field.file_name().map(str::to_string);
        let data = field.bytes().await.map_err(ApiError::bad_request)?;
        parts.push(FormPart { name, filename, data });
    }
    Ok(parts)
}

async fn minidump_endpoint(
    State(app): State<AppState>,
    Path(project_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let received = now_ms();
    let inc = incoming(&app, &project_id, &method, &uri, &headers, body, |_| None).await?;
    let content_type = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let env = if content_type.starts_with("multipart/form-data") {
        let parts = parse_multipart(content_type, inc.body.clone()).await?;
        minidump_upload_to_envelope(parts, received).map_err(ApiError::bad_request)?
    } else {
        // A bare minidump as the request body.
        let parts = vec![FormPart {
            name: "upload_file_minidump".into(),
            filename: Some("minidump.dmp".into()),
            data: Bytes::from(inc.body.clone()),
        }];
        minidump_upload_to_envelope(parts, received).map_err(ApiError::bad_request)?
    };
    let event_id = env.event_id().unwrap_or_default().to_string();
    // Relay never answers a minidump with 429 (crash reporters retry): it accepts and drops.
    if let Some(limit) = check_limits(&app, &inc, true) {
        app.processor.record_outcome(inc.project.id, received, "error", "rate_limited", limit.reason, 1).await?;
    } else {
        spool(&app, inc.project.id, &env, received).await?;
    }
    let hyphenated = uuid::Uuid::parse_str(&event_id).map(|u| u.hyphenated().to_string()).unwrap_or(event_id);
    Ok(hyphenated.into_response())
}
