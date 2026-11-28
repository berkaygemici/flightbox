//! Organizations, projects, DSN keys and project settings.

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::db::{ProjectRow, create_key, create_project, now_s};
use crate::server::{ApiError, AppState};

use super::bootstrap::dsn;
use super::{Caller, base_url, iso, org_id, project};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/organizations/", get(list_orgs))
        .route("/api/0/organizations/{org}/", get(org_detail))
        .route("/api/0/organizations/{org}/projects/", get(list_projects).post(create_project_ep))
        .route("/api/0/teams/{org}/{team}/projects/", axum::routing::post(create_project_team))
        .route("/api/0/projects/{org}/{project}/", get(project_detail).put(update_project))
        .route("/api/0/projects/{org}/{project}/keys/", get(list_keys).post(create_key_ep))
        .route("/api/0/projects/{org}/{project}/keys/{key_id}/", put(update_key).delete(delete_key))
}

/// Settings a project may change through the API, with their bounds.
pub fn project_json(p: &ProjectRow, created: i64) -> Value {
    json!({
        "id": p.id.to_string(),
        "slug": p.slug,
        "name": p.name,
        "platform": p.platform,
        "dateCreated": iso(created),
        "organization": {"slug": p.org_slug},
        "eventRetentionDays": p.event_retention_days,
        "minidumpRetentionDays": p.minidump_retention_days,
        "settings": p.settings,
        // Sentry's project options for grouping (stack trace and fingerprint rules).
        "groupingEnhancements": p.settings.get("groupingEnhancements").and_then(Value::as_str).unwrap_or(""),
        "fingerprintingRules": p.settings.get("fingerprintingRules").and_then(Value::as_str).unwrap_or(""),
    })
}

async fn list_orgs(State(app): State<AppState>, caller: Caller) -> Result<Json<Value>, ApiError> {
    let only = caller.token.org.clone();
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare("SELECT id, slug, name, created_at FROM organizations ORDER BY slug")?;
            let rows = st
                .query_map([], |r| {
                    Ok(json!({"id": r.get::<_, i64>(0)?.to_string(), "slug": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?, "dateCreated": iso(r.get(3)?)}))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows.into_iter().filter(|o| only.as_deref().is_none_or(|s| o["slug"] == s)).collect::<Vec<_>>())
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn org_detail(State(app): State<AppState>, caller: Caller, Path(org): Path<String>) -> Result<Json<Value>, ApiError> {
    let id = org_id(&app, &caller, &org).await?;
    let v = app
        .db
        .call(move |c| {
            Ok(c.query_row("SELECT slug, name, created_at FROM organizations WHERE id = ?", [id], |r| {
                Ok(json!({"id": id.to_string(), "slug": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "dateCreated": iso(r.get(2)?), "features": []}))
            })?)
        })
        .await?;
    Ok(Json(v))
}

fn created_at(c: &Connection, id: i64) -> rusqlite::Result<i64> {
    c.query_row("SELECT created_at FROM projects WHERE id = ?", [id], |r| r.get(0))
}

async fn list_projects(State(app): State<AppState>, caller: Caller, Path(org): Path<String>) -> Result<Json<Value>, ApiError> {
    org_id(&app, &caller, &org).await?;
    let v = app
        .db
        .call(move |c| {
            let ps = crate::db::projects_of_org(c, &org)?;
            let mut out = Vec::new();
            for p in ps {
                out.push(project_json(&p, created_at(c, p.id)?));
            }
            Ok(out)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

/// A URL slug: lowercase ASCII letters, digits and dashes. Turkish and other common Latin letters
/// are folded to ASCII first ("Şefik Stüdyo" → "sefik-studyo").
pub(crate) fn slugify(s: &str) -> String {
    let mut out = String::new();
    let folded: String = s
        .trim()
        .chars()
        .map(|c| match c {
            'ş' | 'Ş' => 's',
            'ğ' | 'Ğ' => 'g',
            'ı' | 'İ' => 'i',
            'ç' | 'Ç' => 'c',
            'ö' | 'Ö' | 'ø' => 'o',
            'ü' | 'Ü' => 'u',
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'û' => 'u',
            'ñ' => 'n',
            'ß' => 's',
            c => c,
        })
        .collect();
    for ch in folded.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(50).collect()
}

async fn create_project_inner(app: &AppState, caller: &Caller, org: &str, body: Value) -> Result<Response, ApiError> {
    caller.require("project:write")?;
    let oid = org_id(app, caller, org).await?;
    let name = body.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty()).ok_or_else(|| ApiError::bad_request("name: This field is required."))?.to_string();
    let slug = body.get("slug").and_then(Value::as_str).map(slugify).unwrap_or_else(|| slugify(&name));
    if slug.is_empty() {
        return Err(ApiError::bad_request("invalid slug"));
    }
    let platform = body.get("platform").and_then(Value::as_str).map(str::to_string);
    let org = org.to_string();
    let v = app
        .db
        .call(move |c| {
            let exists: Option<i64> = c.query_row("SELECT id FROM projects WHERE org_id = ? AND slug = ?", params![oid, slug], |r| r.get(0)).optional()?;
            if exists.is_some() {
                return Ok(Err(ApiError::new(StatusCode::CONFLICT, "A project with this slug already exists.")));
            }
            let id = create_project(c, oid, &slug, &name, platform.as_deref())?;
            create_key(c, id, "Default")?;
            let p = crate::db::project_by_slug(c, &org, &slug)?.expect("just created");
            Ok(Ok(project_json(&p, created_at(c, id)?)))
        })
        .await??;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

async fn create_project_ep(State(app): State<AppState>, caller: Caller, Path(org): Path<String>, Json(body): Json<Value>) -> Result<Response, ApiError> {
    create_project_inner(&app, &caller, &org, body).await
}

async fn create_project_team(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, _team)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    create_project_inner(&app, &caller, &org, body).await
}

async fn project_detail(State(app): State<AppState>, caller: Caller, Path((org, slug)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    let p = project(&app, &caller, &org, &slug).await?;
    let id = p.id;
    let created = app.db.call(move |c| Ok(created_at(c, id)?)).await?;
    Ok(Json(project_json(&p, created)))
}

/// `PUT /projects/{org}/{project}/`: name, platform, retention, and the `settings` object
/// (`spike_protection`, `scrubbing`, `inbound_filters`), and the grouping rules
/// `fingerprintingRules` / `groupingEnhancements`. Unknown settings keys are refused.
async fn update_project(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let mut settings = p.settings.clone();
    if !settings.is_object() {
        settings = json!({});
    }
    if let Some(s) = body.get("settings") {
        let obj = s.as_object().ok_or_else(|| ApiError::bad_request("settings must be an object"))?;
        for (k, v) in obj {
            match k.as_str() {
                "inbound_filters" => {
                    settings[k] = crate::process::filters::validate(v).map_err(ApiError::bad_request)?;
                }
                "spike_protection" | "scrubbing" => {
                    settings[k] = v.clone();
                }
                other => return Err(ApiError::bad_request(format!("unknown setting {other}"))),
            }
        }
    }
    // Grouping rules, under Sentry's project option names; checked by parsing them.
    for k in ["fingerprintingRules", "groupingEnhancements"] {
        if let Some(v) = body.get(k) {
            let text = v.as_str().ok_or_else(|| ApiError::bad_request(format!("{k} must be a string")))?;
            if text.len() > 64 * 1024 {
                return Err(ApiError::bad_request(format!("{k} is too long")));
            }
            settings[k] = json!(text);
        }
    }
    {
        let (fp, enh) = crate::grouping::project_rules(&settings);
        app.processor.grouper.with_rules(&fp, &enh).map_err(ApiError::bad_request)?;
    }
    let days = |k: &str, max: i64| -> Result<Option<i64>, ApiError> {
        match body.get(k) {
            None => Ok(None),
            Some(v) => v.as_i64().filter(|d| (1..=max).contains(d)).map(Some).ok_or_else(|| ApiError::bad_request(format!("{k} must be 1..{max} days"))),
        }
    };
    let event_days = days("eventRetentionDays", 3650)?;
    let dump_days = days("minidumpRetentionDays", 3650)?;
    let name = body.get("name").and_then(Value::as_str).map(str::to_string);
    let platform = body.get("platform").and_then(Value::as_str).map(str::to_string);
    let pid = p.id;
    let (o, s) = (org.clone(), slug.clone());
    let v = app
        .db
        .call(move |c| {
            c.execute(
                "UPDATE projects SET settings = ?, name = COALESCE(?, name), platform = COALESCE(?, platform),
                 event_retention_days = COALESCE(?, event_retention_days), minidump_retention_days = COALESCE(?, minidump_retention_days) WHERE id = ?",
                params![settings.to_string(), name, platform, event_days, dump_days, pid],
            )?;
            let p = crate::db::project_by_slug(c, &o, &s)?.expect("exists");
            Ok(project_json(&p, created_at(c, pid)?))
        })
        .await?;
    Ok(Json(v))
}

fn key_json(base: &str, project_id: i64, r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let public: String = r.get(1)?;
    let secret: String = r.get(2)?;
    let count: Option<i64> = r.get(5)?;
    let window: Option<i64> = r.get(6)?;
    Ok(json!({
        "id": r.get::<_, i64>(0)?.to_string(),
        "name": r.get::<_, String>(3)?,
        "label": r.get::<_, String>(3)?,
        "public": public,
        "secret": secret,
        "projectId": project_id,
        "isActive": r.get::<_, i64>(4)? == 1,
        "rateLimit": match (count, window) { (Some(c), Some(w)) => json!({"count": c, "window": w}), _ => Value::Null },
        "dsn": {
            "public": dsn(base, &public, project_id),
            "secret": dsn(base, &format!("{public}:{secret}"), project_id),
            "minidump": format!("{}/api/{project_id}/minidump/?sentry_key={public}", base.trim_end_matches('/')),
            "envelope": format!("{}/api/{project_id}/envelope/", base.trim_end_matches('/')),
            "store": format!("{}/api/{project_id}/store/", base.trim_end_matches('/')),
        },
        "dateCreated": iso(r.get(7)?),
    }))
}

const KEY_COLS: &str = "id, public_key, secret_key, label, is_active, rate_limit_count, rate_limit_window, created_at";

async fn list_keys(State(app): State<AppState>, caller: Caller, Path((org, slug)): Path<(String, String)>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let p = project(&app, &caller, &org, &slug).await?;
    caller.require("project:read")?;
    let base = base_url(&app, &headers);
    let pid = p.id;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(&format!("SELECT {KEY_COLS} FROM project_keys WHERE project_id = ? ORDER BY id"))?;
            let rows = st.query_map([pid], |r| key_json(&base, pid, r))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn create_key_ep(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Result<Response, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let base = base_url(&app, &headers);
    let label = body.as_ref().and_then(|b| b.get("name")).and_then(Value::as_str).unwrap_or("Default").to_string();
    let pid = p.id;
    let v = app
        .db
        .call(move |c| {
            let (id, _) = create_key(c, pid, &label)?;
            Ok(c.query_row(&format!("SELECT {KEY_COLS} FROM project_keys WHERE id = ?"), [id], |r| key_json(&base, pid, r))?)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

/// `PUT .../keys/{id}/`: `name`, `isActive`, `rateLimit: {count, window}` (null removes it).
async fn update_key(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug, key_id)): Path<(String, String, i64)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let base = base_url(&app, &headers);
    let pid = p.id;
    let v = app
        .db
        .call(move |c| {
            let exists: Option<i64> = c.query_row("SELECT id FROM project_keys WHERE id = ? AND project_id = ?", params![key_id, pid], |r| r.get(0)).optional()?;
            if exists.is_none() {
                return Ok(Err(ApiError::not_found("key not found")));
            }
            if let Some(n) = body.get("name").and_then(Value::as_str) {
                c.execute("UPDATE project_keys SET label = ? WHERE id = ?", params![n, key_id])?;
            }
            if let Some(a) = body.get("isActive").and_then(Value::as_bool) {
                c.execute("UPDATE project_keys SET is_active = ? WHERE id = ?", params![a as i64, key_id])?;
            }
            match body.get("rateLimit") {
                Some(Value::Null) => {
                    c.execute("UPDATE project_keys SET rate_limit_count = NULL, rate_limit_window = NULL WHERE id = ?", [key_id])?;
                }
                Some(rl) => {
                    let (Some(count), Some(window)) = (rl.get("count").and_then(Value::as_i64), rl.get("window").and_then(Value::as_i64)) else {
                        return Ok(Err(ApiError::bad_request("rateLimit needs count and window")));
                    };
                    if count < 0 || window <= 0 {
                        return Ok(Err(ApiError::bad_request("rateLimit count must be >= 0 and window > 0")));
                    }
                    c.execute("UPDATE project_keys SET rate_limit_count = ?, rate_limit_window = ? WHERE id = ?", params![count, window, key_id])?;
                }
                None => {}
            }
            Ok(Ok(c.query_row(&format!("SELECT {KEY_COLS} FROM project_keys WHERE id = ?"), [key_id], |r| key_json(&base, pid, r))?))
        })
        .await??;
    Ok(Json(v))
}

async fn delete_key(State(app): State<AppState>, caller: Caller, Path((org, slug, key_id)): Path<(String, String, i64)>) -> Result<Response, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let pid = p.id;
    let n = app.db.call(move |c| Ok(c.execute("DELETE FROM project_keys WHERE id = ? AND project_id = ?", params![key_id, pid])?)).await?;
    if n == 0 {
        return Err(ApiError::not_found("key not found"));
    }
    let _ = now_s();
    Ok(StatusCode::NO_CONTENT.into_response())
}
