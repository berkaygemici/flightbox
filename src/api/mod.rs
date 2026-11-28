//! The HTTP API (`/api/0/...`): what `sentry-cli` talks to, and what a frontend builds on.
//! Paths, payloads and response shapes follow Sentry's API as `sentry-cli` 3.x uses it
//! (`src/api/mod.rs` in sentry-cli).

pub mod alert_rules;
pub mod bootstrap;
pub mod committers;
pub mod difs;
pub mod issues;
pub mod projects;
pub mod releases;
pub mod search;
pub mod setup;
pub mod tokens;
pub mod unmerge;
pub mod users;
pub mod views;

use axum::Router;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, header};
use axum::routing::get;
use serde_json::{Value, json};

use crate::db::{ProjectRow, project_by_slug};
use crate::server::{ApiError, AppState};

use self::tokens::TokenInfo;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/", get(index))
        .merge(projects::router())
        .merge(difs::router())
        .merge(releases::router())
        .merge(issues::router())
        .merge(alert_rules::router())
        .merge(users::router())
        .merge(views::router())
        .merge(unmerge::router())
        .merge(committers::router())
        .merge(setup::router())
}

/// An authenticated API caller (`Authorization: Bearer <token>`).
#[derive(Debug, Clone)]
pub struct Caller {
    pub token: TokenInfo,
}

impl Caller {
    pub fn require(&self, scope: &str) -> Result<(), ApiError> {
        if self.token.has_scope(scope) || self.token.has_scope(&admin_of(scope)) {
            Ok(())
        } else {
            Err(ApiError::forbidden(format!("token lacks the {scope} scope")))
        }
    }

    /// Organization tokens may only touch their own organization.
    pub fn check_org(&self, org: &str) -> Result<(), ApiError> {
        match &self.token.org {
            Some(o) if o != org => Err(ApiError::forbidden("token belongs to another organization")),
            _ => Ok(()),
        }
    }
}

fn admin_of(scope: &str) -> String {
    match scope.split_once(':') {
        Some((res, _)) => format!("{res}:admin"),
        None => scope.to_string(),
    }
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &AppState) -> Result<Self, Self::Rejection> {
        let raw = match bearer(&parts.headers) {
            Some(t) => t,
            None => {
                let t = users::session_cookie(&parts.headers)
                    .ok_or_else(|| ApiError::unauthorized("Authentication credentials were not provided."))?;
                // Cookies travel with cross-site requests: changes must come from this site.
                let safe = matches!(parts.method, axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS);
                if !safe && !same_origin(&parts.headers) {
                    return Err(ApiError::forbidden("cross-site request refused"));
                }
                t
            }
        };
        let token = app
            .db
            .call(move |c| Ok(tokens::verify(c, &raw)?))
            .await?
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?;
        Ok(Caller { token })
    }
}

/// `Origin` (or `Referer`) names the host this request was sent to.
fn same_origin(headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let origin = headers
        .get(header::ORIGIN)
        .or_else(|| headers.get(header::REFERER))
        .and_then(|h| h.to_str().ok());
    match origin {
        Some(o) => o.split("://").nth(1).map(|rest| rest.split('/').next().unwrap_or("")) == Some(host),
        None => false,
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = v.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("token")).then(|| token.trim().to_string())
}

/// Loads a project by org/project slug, checking the caller may see it.
pub async fn project(app: &AppState, caller: &Caller, org: &str, slug: &str) -> Result<ProjectRow, ApiError> {
    caller.check_org(org)?;
    let (o, s) = (org.to_string(), slug.to_string());
    app.db
        .call(move |c| Ok(project_by_slug(c, &o, &s)?))
        .await?
        .ok_or_else(|| ApiError::not_found("The requested resource does not exist"))
}

/// Organization id by slug.
pub async fn org_id(app: &AppState, caller: &Caller, org: &str) -> Result<i64, ApiError> {
    caller.check_org(org)?;
    let o = org.to_string();
    app.db
        .call(move |c| {
            Ok(rusqlite::OptionalExtension::optional(c.query_row(
                "SELECT id FROM organizations WHERE slug = ?",
                [&o],
                |r| r.get::<_, i64>(0),
            ))?)
        })
        .await?
        .ok_or_else(|| ApiError::not_found("The requested resource does not exist"))
}

/// `GET /api/0/`: what `sentry-cli info` checks.
async fn index(app: axum::extract::State<AppState>, caller: Caller) -> Result<axum::Json<Value>, ApiError> {
    let user = match caller.token.user_id {
        Some(uid) => app
            .db
            .call(move |c| {
                Ok(c.query_row("SELECT id, email, name FROM users WHERE id = ?", [uid], |r| {
                    Ok(json!({"id": r.get::<_, i64>(0)?.to_string(), "email": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?}))
                })?)
            })
            .await?,
        None => Value::Null,
    };
    Ok(axum::Json(json!({
        "version": "0",
        "auth": {"scopes": caller.token.scopes},
        "user": user,
    })))
}

/// ISO 8601 for a unix timestamp in seconds.
pub fn iso(secs: i64) -> String {
    crate::process::normalize::iso_ms(secs * 1000)
}

pub fn iso_opt(secs: Option<i64>) -> Value {
    secs.map(|s| Value::String(iso(s))).unwrap_or(Value::Null)
}

/// Parses an ISO 8601 date into unix seconds.
pub fn parse_iso(s: &str) -> Option<i64> {
    crate::process::normalize::parse_timestamp_ms(&Value::String(s.to_string())).map(|ms| ms / 1000)
}

/// The externally visible base URL of this server, for absolute URLs in responses.
pub fn base_url(app: &AppState, headers: &HeaderMap) -> String {
    if let Some(u) = &app.config.public_url {
        return u.clone();
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("127.0.0.1:8899");
    let proto = headers.get("x-forwarded-proto").and_then(|h| h.to_str().ok()).unwrap_or("http");
    format!("{proto}://{host}")
}
