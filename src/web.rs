//! The web UI: the Svelte app in `web/` is built to `web/dist` and embedded in the binary, so the
//! service stays one file. Unknown paths outside the API serve `index.html` (client routing).

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

#[derive(rust_embed::RustEmbed)]
#[folder = "web/dist/"]
#[allow_missing = true]
struct Assets;

pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return (StatusCode::NOT_FOUND, axum::Json(serde_json::json!({"detail": "The requested resource does not exist"}))).into_response();
    }
    if let Some(file) = (!path.is_empty()).then(|| Assets::get(path)).flatten() {
        let mut resp = Response::new(Body::from(file.data.into_owned()));
        let mime = file.metadata.mimetype();
        resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(mime).unwrap_or(HeaderValue::from_static("application/octet-stream")));
        // Vite fingerprints everything under assets/.
        let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        return resp;
    }
    match Assets::get("index.html") {
        Some(index) => {
            let mut resp = Response::new(Body::from(index.data.into_owned()));
            resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
            resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            resp.headers_mut().insert("x-frame-options", HeaderValue::from_static("DENY"));
            resp.headers_mut().insert("x-content-type-options", HeaderValue::from_static("nosniff"));
            resp.headers_mut().insert("referrer-policy", HeaderValue::from_static("same-origin"));
            resp
        }
        None => (StatusCode::NOT_FOUND, "the web UI was not built into this binary (cd web && npm run build)").into_response(),
    }
}
