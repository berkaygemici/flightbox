//! Users, sessions and tokens.
//!
//! * `POST /api/0/auth/login/` `{email, password}` → an HttpOnly session cookie (30 days);
//!   `POST /api/0/auth/logout/`; `GET /api/0/users/me/`.
//! * Members of the organization: `GET/POST /api/0/organizations/{org}/members/`,
//!   `PUT/DELETE .../members/{id}/` (admins only).
//! * Personal tokens: `GET/POST /api/0/api-tokens/`, `DELETE /api/0/api-tokens/{id}/`.
//! * CI tokens for sentry-cli: `POST /api/0/organizations/{org}/org-auth-tokens/` (admins).
//!
//! Admins get every scope; members can read and change issues and releases but not manage
//! users, projects or keys.

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::db::{now_s, random_hex};
use crate::server::{ApiError, AppState};

use super::bootstrap::{hash_password, verify_password};
use super::tokens::{ALL_SCOPES, create_org_token, hash};
use super::{Caller, base_url, iso, org_id};

pub const MEMBER_SCOPES: &str = "org:read project:read project:releases event:read event:write member:read";
pub const SESSION_COOKIE: &str = "flightbox_session";
const SESSION_DAYS: i64 = 30;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/auth/login/", post(login))
        .route("/api/0/auth/logout/", post(logout))
        .route("/api/0/users/me/", get(me))
        .route("/api/0/organizations/{org}/members/", get(list_members).post(create_member))
        .route("/api/0/organizations/{org}/members/{id}/", axum::routing::put(update_member).delete(delete_member))
        .route("/api/0/api-tokens/", get(list_tokens).post(create_token))
        .route("/api/0/api-tokens/{id}/", delete(revoke_token))
        .route("/api/0/organizations/{org}/org-auth-tokens/", post(create_org_token_ep))
}

pub fn scopes_for(is_admin: bool) -> &'static str {
    if is_admin { ALL_SCOPES } else { MEMBER_SCOPES }
}

fn user_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?.to_string(),
        "email": r.get::<_, String>(1)?,
        "name": r.get::<_, String>(2)?,
        "isAdmin": r.get::<_, i64>(3)? == 1,
        "hasPassword": r.get::<_, Option<String>>(4)?.is_some(),
        "dateJoined": iso(r.get(5)?),
    }))
}

const USER_COLS: &str = "id, email, name, is_admin, password_hash, created_at";

async fn login(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let email = body.get("email").and_then(Value::as_str).unwrap_or("").trim().to_lowercase();
    let password = body.get("password").and_then(Value::as_str).unwrap_or("").to_string();
    let found = app
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT id, password_hash, is_admin FROM users WHERE lower(email) = ?",
                [&email],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, i64>(2)? == 1)),
            )
            .optional()?)
        })
        .await?;
    let ok = match &found {
        Some((_, Some(h), _)) => {
            let (h, p) = (h.clone(), password.clone());
            tokio::task::spawn_blocking(move || verify_password(&p, &h)).await.unwrap_or(false)
        }
        _ => false,
    };
    let Some((user_id, _, is_admin)) = found.filter(|_| ok) else {
        // Slow down guessing.
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        return Err(ApiError::unauthorized("Invalid email or password"));
    };
    session_response(&app, &headers, user_id, is_admin, json!({})).await
}

/// Starts a browser session for a user: a session token in an HttpOnly cookie, and the user in
/// the body (merged into `extra`). Shared by login and first-run setup.
pub(crate) async fn session_response(app: &AppState, headers: &HeaderMap, user_id: i64, is_admin: bool, mut extra: Value) -> Result<Response, ApiError> {
    let token = format!("sntrysess_{}", random_hex(32));
    let expires = now_s() + SESSION_DAYS * 86400;
    let (t2, scopes) = (token.clone(), scopes_for(is_admin));
    let user = app
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO api_tokens (user_id, token_hash, token_hint, name, scopes, kind, created_at, expires_at) VALUES (?, ?, 'session', 'session', ?, 'session', ?, ?)",
                params![user_id, hash(&t2), scopes, now_s(), expires],
            )?;
            Ok(c.query_row(&format!("SELECT {USER_COLS} FROM users WHERE id = ?"), [user_id], user_json)?)
        })
        .await?;
    let secure = base_url(app, headers).starts_with("https://");
    let cookie = format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
        SESSION_DAYS * 86400,
        if secure { "; Secure" } else { "" }
    );
    extra["user"] = user;
    let mut resp = Json(extra).into_response();
    resp.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).map_err(anyhow::Error::from)?);
    Ok(resp)
}

async fn logout(State(app): State<AppState>, caller: Caller) -> Result<Response, ApiError> {
    let id = caller.token.id;
    app.db.call(move |c| Ok(c.execute("DELETE FROM api_tokens WHERE id = ? AND kind = 'session'", [id])?)).await?;
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_static("flightbox_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"));
    Ok(resp)
}

async fn me(State(app): State<AppState>, caller: Caller) -> Result<Json<Value>, ApiError> {
    let uid = caller.token.user_id.ok_or_else(|| ApiError::not_found("organization tokens have no user"))?;
    let v = app
        .db
        .call(move |c| Ok(c.query_row(&format!("SELECT {USER_COLS} FROM users WHERE id = ?"), [uid], user_json)?))
        .await?;
    Ok(Json(json!({"user": v, "scopes": caller.token.scopes})))
}

async fn list_members(State(app): State<AppState>, caller: Caller, Path(org): Path<String>) -> Result<Json<Value>, ApiError> {
    org_id(&app, &caller, &org).await?;
    caller.require("member:read")?;
    let v = app
        .db
        .call(|c| {
            let mut st = c.prepare(&format!("SELECT {USER_COLS} FROM users ORDER BY email"))?;
            let rows = st.query_map([], user_json)?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn create_member(State(app): State<AppState>, caller: Caller, Path(org): Path<String>, Json(body): Json<Value>) -> Result<Response, ApiError> {
    org_id(&app, &caller, &org).await?;
    caller.require("org:admin")?;
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|e| e.trim().to_lowercase())
        .filter(|e| e.contains('@') && e.len() <= 254)
        .ok_or_else(|| ApiError::bad_request("a valid email is required"))?;
    let password = body.get("password").and_then(Value::as_str).map(str::to_string);
    if password.as_ref().is_some_and(|p| p.chars().count() < 10) {
        return Err(ApiError::bad_request("password must be at least 10 characters"));
    }
    let name = body.get("name").and_then(Value::as_str).unwrap_or_else(|| email.split('@').next().unwrap_or("")).to_string();
    let is_admin = body.get("isAdmin").and_then(Value::as_bool).unwrap_or(false);
    let ph = match password {
        Some(p) => Some(tokio::task::spawn_blocking(move || hash_password(&p)).await.map_err(anyhow::Error::from)??),
        None => None,
    };
    let v = app
        .db
        .call(move |c| {
            if c.query_row("SELECT 1 FROM users WHERE lower(email) = ?", [&email], |_| Ok(())).optional()?.is_some() {
                return Ok(Err(ApiError::new(StatusCode::CONFLICT, "a user with this email exists")));
            }
            c.execute(
                "INSERT INTO users (email, name, password_hash, is_admin, created_at) VALUES (?, ?, ?, ?, ?)",
                params![email, name, ph, is_admin as i64, now_s()],
            )?;
            Ok(Ok(c.query_row(&format!("SELECT {USER_COLS} FROM users WHERE id = ?"), [c.last_insert_rowid()], user_json)?))
        })
        .await??;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

/// Admins change anyone; users may change their own name and password.
async fn update_member(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, id)): Path<(String, i64)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    org_id(&app, &caller, &org).await?;
    let is_self = caller.token.user_id == Some(id);
    if !is_self {
        caller.require("org:admin")?;
    }
    if body.get("isAdmin").is_some() {
        caller.require("org:admin")?;
    }
    let ph = match body.get("password").and_then(Value::as_str) {
        Some(p) if p.chars().count() < 10 => return Err(ApiError::bad_request("password must be at least 10 characters")),
        Some(p) => {
            let p = p.to_string();
            Some(tokio::task::spawn_blocking(move || hash_password(&p)).await.map_err(anyhow::Error::from)??)
        }
        None => None,
    };
    let name = body.get("name").and_then(Value::as_str).map(str::to_string);
    let admin = body.get("isAdmin").and_then(Value::as_bool);
    let v = app
        .db
        .call(move |c| {
            let exists = c.query_row("SELECT 1 FROM users WHERE id = ?", [id], |_| Ok(())).optional()?;
            if exists.is_none() {
                return Ok(None);
            }
            if let Some(n) = name {
                c.execute("UPDATE users SET name = ? WHERE id = ?", params![n, id])?;
            }
            if let Some(h) = ph {
                c.execute("UPDATE users SET password_hash = ? WHERE id = ?", params![h, id])?;
                // A new password ends other sessions.
                c.execute("DELETE FROM api_tokens WHERE user_id = ? AND kind = 'session'", [id])?;
            }
            if let Some(a) = admin {
                c.execute("UPDATE users SET is_admin = ? WHERE id = ?", params![a as i64, id])?;
                c.execute("UPDATE api_tokens SET scopes = ? WHERE user_id = ? AND kind = 'session'", params![scopes_for(a), id])?;
            }
            Ok(Some(c.query_row(&format!("SELECT {USER_COLS} FROM users WHERE id = ?"), [id], user_json)?))
        })
        .await?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    Ok(Json(v))
}

async fn delete_member(State(app): State<AppState>, caller: Caller, Path((org, id)): Path<(String, i64)>) -> Result<Response, ApiError> {
    org_id(&app, &caller, &org).await?;
    caller.require("org:admin")?;
    if caller.token.user_id == Some(id) {
        return Err(ApiError::bad_request("you cannot remove yourself"));
    }
    let n = app.db.call(move |c| Ok(c.execute("DELETE FROM users WHERE id = ?", [id])?)).await?;
    if n == 0 {
        return Err(ApiError::not_found("user not found"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn token_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?.to_string(),
        "name": r.get::<_, String>(1)?,
        "tokenLastCharacters": r.get::<_, String>(2)?,
        "scopes": r.get::<_, String>(3)?.split_whitespace().collect::<Vec<_>>(),
        "dateCreated": iso(r.get(4)?),
        "lastUsed": r.get::<_, Option<i64>>(5)?.map(iso),
    }))
}

async fn list_tokens(State(app): State<AppState>, caller: Caller) -> Result<Json<Value>, ApiError> {
    let uid = caller.token.user_id.ok_or_else(|| ApiError::forbidden("organization tokens have no personal tokens"))?;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare("SELECT id, name, token_hint, scopes, created_at, last_used_at FROM api_tokens WHERE user_id = ? AND kind = 'user' ORDER BY id")?;
            let rows = st.query_map([uid], token_json)?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

/// Creates a personal token with the caller's scopes (or fewer). The token is shown once.
async fn create_token(State(app): State<AppState>, caller: Caller, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let uid = caller.token.user_id.ok_or_else(|| ApiError::forbidden("organization tokens cannot create tokens"))?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or("token").to_string();
    let wanted: Vec<String> = body
        .get("scopes")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
        .unwrap_or_else(|| caller.token.scopes.clone());
    if let Some(bad) = wanted.iter().find(|s| !caller.token.scopes.contains(s)) {
        return Err(ApiError::forbidden(format!("you do not have the {bad} scope")));
    }
    let scopes = wanted.join(" ");
    let (token, v) = app
        .db
        .call(move |c| {
            let t = super::tokens::create_token(c, Some(uid), &name, &scopes)?;
            let v = c.query_row(
                "SELECT id, name, token_hint, scopes, created_at, last_used_at FROM api_tokens WHERE id = ?",
                [c.last_insert_rowid()],
                token_json,
            )?;
            Ok((t, v))
        })
        .await?;
    let mut v = v;
    v["token"] = json!(token);
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

async fn revoke_token(State(app): State<AppState>, caller: Caller, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let uid = caller.token.user_id;
    let admin = caller.token.has_scope("org:admin");
    let n = app
        .db
        .call(move |c| Ok(c.execute("DELETE FROM api_tokens WHERE id = ? AND (user_id = ? OR (? AND user_id IS NULL))", params![id, uid, admin])?))
        .await?;
    if n == 0 {
        return Err(ApiError::not_found("token not found"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// An organization token for a build machine: `sentry-cli` takes the server URL from it.
async fn create_org_token_ep(
    State(app): State<AppState>,
    caller: Caller,
    Path(org): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    org_id(&app, &caller, &org).await?;
    caller.require("org:admin")?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or("build").to_string();
    let url = base_url(&app, &headers);
    let token = app.db.call(move |c| Ok(create_org_token(c, &org, &url, &name)?)).await?;
    Ok((StatusCode::CREATED, Json(json!({"token": token, "name": body.get("name")}))).into_response())
}

/// Reads the session cookie for the `Caller` extractor.
pub fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == SESSION_COOKIE)
        .map(|(_, v)| v.to_string())
        .filter(|v| !v.is_empty())
}
