//! HTTP server: Sentry ingest endpoints.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::json;

use crate::auth;
use crate::capture::Capture;
use crate::decode;
use crate::envelope::Envelope;

pub struct AppState {
    pub capture: Option<Capture>,
    pub max_body: usize,
}

pub type SharedState = Arc<AppState>;

pub fn router(state: SharedState) -> Router {
    let api = Router::new()
        .route("/api/{project_id}/envelope/", post(envelope))
        .route("/api/{project_id}/envelope", post(envelope))
        .route("/api/{project_id}/store/", post(store))
        .route("/api/{project_id}/store", post(store))
        .route("/api/{project_id}/minidump/", post(minidump))
        .route("/api/{project_id}/minidump", post(minidump))
        .route("/health", get(|| async { "ok" }));
    api.layer(axum::extract::DefaultBodyLimit::max(state.max_body))
        .with_state(state)
}

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, axum::Json(json!({ "detail": self.1 }))).into_response()
    }
}

fn bad_request(e: impl ToString) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, e.to_string())
}

/// What every ingest handler starts with: capture, decode, authenticate.
struct Incoming {
    auth: Option<auth::ClientAuth>,
    body: Vec<u8>,
}

fn incoming(
    state: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Bytes,
) -> Result<Incoming, ApiError> {
    if let Some(c) = &state.capture
        && let Err(e) = c.write(method, uri, headers, &body)
    {
        tracing::warn!("capture failed: {e}");
    }
    let encoding = headers.get(header::CONTENT_ENCODING).and_then(|v| v.to_str().ok());
    let body = decode::decode_body(encoding, body.to_vec(), state.max_body).map_err(bad_request)?;
    let auth = match auth::from_request(headers, uri.query()) {
        Ok(a) => Some(a),
        Err(auth::AuthError::Missing) => None,
        Err(e) => return Err(ApiError(StatusCode::UNAUTHORIZED, e.to_string())),
    };
    Ok(Incoming { auth, body })
}

async fn envelope(
    State(state): State<SharedState>,
    Path(project_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let inc = incoming(&state, &method, &uri, &headers, body)?;
    if inc.body.is_empty() {
        return Err(bad_request("empty body"));
    }
    let env = Envelope::parse(Bytes::from(inc.body)).map_err(bad_request)?;
    let key = match inc.auth {
        Some(a) => a.public_key,
        None => {
            let dsn = env.dsn().ok_or(ApiError(StatusCode::UNAUTHORIZED, "missing authorization information".into()))?;
            auth::parse_dsn(dsn).map_err(|e| ApiError(StatusCode::UNAUTHORIZED, e.to_string()))?.public_key
        }
    };
    tracing::info!(
        project_id,
        key,
        items = ?env.items.iter().map(|i| i.ty().to_string()).collect::<Vec<_>>(),
        "envelope"
    );
    Ok(axum::Json(json!({ "id": env.event_id() })).into_response())
}

async fn store(
    State(state): State<SharedState>,
    Path(project_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let inc = incoming(&state, &method, &uri, &headers, body)?;
    let event: serde_json::Value = serde_json::from_slice(&inc.body).map_err(bad_request)?;
    tracing::info!(project_id, "store");
    Ok(axum::Json(json!({ "id": event.get("event_id") })).into_response())
}

async fn minidump(
    State(state): State<SharedState>,
    Path(project_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let inc = incoming(&state, &method, &uri, &headers, body)?;
    tracing::info!(project_id, len = inc.body.len(), "minidump");
    let id = uuid::Uuid::new_v4().simple().to_string();
    // Crashpad reads the response body as the crash report id.
    Ok((StatusCode::OK, id).into_response())
}
