//! The HTTP API (`/api/0/...`): what `sentry-cli` talks to, and what a frontend builds on.

pub mod bootstrap;
pub mod tokens;

use axum::Router;

use crate::server::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
}
