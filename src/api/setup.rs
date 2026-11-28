//! First-run setup from the browser: the first account, the studio (organization) and the first
//! game (project), without the `flightbox init` command.
//!
//! Only possible while no account exists, and only with the one-time token the server prints to
//! its log at startup: a server reachable from the internet must not hand its admin account to
//! whoever finds it first.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use rusqlite::params;
use serde_json::{Value, json};

use crate::db::{create_key, create_org, create_project, now_s};
use crate::server::{ApiError, AppState};

use super::bootstrap::hash_password;
use super::projects::slugify;

pub fn router() -> Router<AppState> {
    Router::new().route("/api/0/setup/", get(status).post(setup))
}

/// Whether the server still waits for its first account.
async fn status(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let users: i64 = app.db.call(|c| Ok(c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?)).await?;
    Ok(Json(json!({"needed": users == 0})))
}

fn field<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// Constant-time comparison, so the token cannot be guessed byte by byte from timing.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn setup(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let expected = app.setup_token.lock().unwrap().clone();
    let given = field(&body, "token").unwrap_or("");
    if !expected.is_some_and(|e| same(&e, given)) {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        return Err(ApiError::new(StatusCode::FORBIDDEN, "This setup link is not valid. Use the one in the server's log."));
    }
    let email = field(&body, "email").filter(|e| e.contains('@')).ok_or_else(|| ApiError::bad_request("A valid email is required."))?.to_lowercase();
    let password = body.get("password").and_then(Value::as_str).unwrap_or("").to_string();
    if password.chars().count() < 10 {
        return Err(ApiError::bad_request("The password needs at least 10 characters."));
    }
    let name = field(&body, "name").map(str::to_string).unwrap_or_else(|| email.split('@').next().unwrap_or("").to_string());
    let org_name = field(&body, "organization").ok_or_else(|| ApiError::bad_request("A studio name is required."))?.to_string();
    let project_name = field(&body, "project").ok_or_else(|| ApiError::bad_request("A game name is required."))?.to_string();
    let (org_slug, project_slug) = (slugify(&org_name), slugify(&project_name));
    if org_slug.is_empty() || project_slug.is_empty() {
        return Err(ApiError::bad_request("Names need at least one letter or digit."));
    }
    let platform = field(&body, "platform").unwrap_or("unity").to_string();
    let hash = tokio::task::spawn_blocking(move || hash_password(&password)).await.map_err(anyhow::Error::from)??;

    let (os, ps) = (org_slug.clone(), project_slug.clone());
    let user_id = app
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            // Checked inside the transaction: two tabs racing for setup cannot both win.
            let users: i64 = tx.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
            if users > 0 {
                return Ok(Err(ApiError::new(StatusCode::CONFLICT, "Setup is already done. Sign in instead.")));
            }
            let org_id = create_org(&tx, &os, &org_name)?;
            let project_id = create_project(&tx, org_id, &ps, &project_name, Some(&platform))?;
            create_key(&tx, project_id, "Default")?;
            tx.execute(
                "INSERT INTO users (email, name, password_hash, is_admin, created_at) VALUES (?, ?, ?, 1, ?)",
                params![email, name, hash, now_s()],
            )?;
            let id = tx.last_insert_rowid();
            tx.commit()?;
            Ok(Ok(id))
        })
        .await??;
    *app.setup_token.lock().unwrap() = None;
    tracing::info!(org = org_slug, project = project_slug, "first account created through setup");
    super::users::session_response(&app, &headers, user_id, true, json!({"organization": {"slug": org_slug}, "project": {"slug": project_slug}})).await
}
