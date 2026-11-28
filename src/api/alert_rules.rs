//! Alert rule management: `/api/0/projects/{org}/{project}/alert-rules/`.

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::alerts::{Alert, deliver, validate};
use crate::db::now_s;
use crate::server::{ApiError, AppState};

use super::{Caller, iso, project};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/projects/{org}/{project}/alert-rules/", get(list).post(create))
        .route("/api/0/projects/{org}/{project}/alert-rules/{id}/", get(detail).put(update).delete(delete))
        .route("/api/0/projects/{org}/{project}/alert-rules/{id}/test/", post(test))
}

fn rule_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let parse = |s: String| serde_json::from_str::<Value>(&s).unwrap_or(Value::Null);
    Ok(json!({
        "id": r.get::<_, i64>(0)?.to_string(),
        "name": r.get::<_, String>(1)?,
        "enabled": r.get::<_, i64>(2)? == 1,
        "conditions": parse(r.get(3)?),
        "filters": parse(r.get(4)?),
        "actions": parse(r.get(5)?),
        "frequency_minutes": r.get::<_, i64>(6)?,
        "dateCreated": iso(r.get(7)?),
        "lastFired": r.get::<_, Option<i64>>(8)?.map(iso),
    }))
}

const COLS: &str = "id, name, enabled, conditions, filters, actions, frequency_minutes, created_at, (SELECT MAX(fired_at) FROM alert_fires f WHERE f.rule_id = alert_rules.id)";

fn get_rule(c: &Connection, project_id: i64, id: i64) -> rusqlite::Result<Option<Value>> {
    c.query_row(&format!("SELECT {COLS} FROM alert_rules WHERE id = ? AND project_id = ?"), params![id, project_id], rule_json).optional()
}

async fn list(State(app): State<AppState>, caller: Caller, Path((org, slug)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("project:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(&format!("SELECT {COLS} FROM alert_rules WHERE project_id = ? ORDER BY id"))?;
            let rows = st.query_map([p.id], rule_json)?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn create(State(app): State<AppState>, caller: Caller, Path((org, slug)): Path<(String, String)>, Json(body): Json<Value>) -> Result<Response, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let r = validate(&body).map_err(ApiError::bad_request)?;
    let v = app
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO alert_rules (project_id, name, enabled, conditions, filters, actions, frequency_minutes, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![p.id, r["name"].as_str(), r["enabled"].as_bool().unwrap_or(true) as i64, r["conditions"].to_string(), r["filters"].to_string(),
                        r["actions"].to_string(), r["frequency_minutes"].as_i64(), now_s()],
            )?;
            Ok(get_rule(c, p.id, c.last_insert_rowid())?.expect("just inserted"))
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

async fn detail(State(app): State<AppState>, caller: Caller, Path((org, slug, id)): Path<(String, String, i64)>) -> Result<Json<Value>, ApiError> {
    caller.require("project:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let v = app.db.call(move |c| Ok(get_rule(c, p.id, id)?)).await?.ok_or_else(|| ApiError::not_found("rule not found"))?;
    Ok(Json(v))
}

async fn update(State(app): State<AppState>, caller: Caller, Path((org, slug, id)): Path<(String, String, i64)>, Json(body): Json<Value>) -> Result<Json<Value>, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let r = validate(&body).map_err(ApiError::bad_request)?;
    let v = app
        .db
        .call(move |c| {
            let n = c.execute(
                "UPDATE alert_rules SET name = ?, enabled = ?, conditions = ?, filters = ?, actions = ?, frequency_minutes = ? WHERE id = ? AND project_id = ?",
                params![r["name"].as_str(), r["enabled"].as_bool().unwrap_or(true) as i64, r["conditions"].to_string(), r["filters"].to_string(),
                        r["actions"].to_string(), r["frequency_minutes"].as_i64(), id, p.id],
            )?;
            if n == 0 {
                return Ok(None);
            }
            Ok(get_rule(c, p.id, id)?)
        })
        .await?
        .ok_or_else(|| ApiError::not_found("rule not found"))?;
    Ok(Json(v))
}

async fn delete(State(app): State<AppState>, caller: Caller, Path((org, slug, id)): Path<(String, String, i64)>) -> Result<Response, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let n = app.db.call(move |c| Ok(c.execute("DELETE FROM alert_rules WHERE id = ? AND project_id = ?", params![id, p.id])?)).await?;
    if n == 0 {
        return Err(ApiError::not_found("rule not found"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Sends a sample alert through the rule's actions, to check a webhook.
async fn test(State(app): State<AppState>, caller: Caller, Path((org, slug, id)): Path<(String, String, i64)>) -> Result<Json<Value>, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let pid = p.id;
    let rule = app.db.call(move |c| Ok(get_rule(c, pid, id)?)).await?.ok_or_else(|| ApiError::not_found("rule not found"))?;
    let alert = Alert {
        rule_id: id,
        key: "test".into(),
        rule_name: rule["name"].as_str().unwrap_or("").to_string(),
        reason: "Test".into(),
        issue_id: 0,
        title: format!("Test alert from flightbox ({})", p.slug),
        description: "If you can read this, the webhook works.".into(),
        fields: vec![],
        url: None,
        color: 0x2D_7F_F9,
        actions: rule["actions"].as_array().cloned().unwrap_or_default(),
    };
    deliver(&app.processor.http, &alert).await.map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, format!("delivery failed: {e}")))?;
    Ok(Json(json!({"sent": true})))
}
