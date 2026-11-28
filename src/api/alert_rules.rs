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
        .route("/api/0/projects/{org}/{project}/alert-rules/{id}/deliveries/", get(deliveries))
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
        "lastDelivery": r.get::<_, Option<String>>(9)?.and_then(|s| serde_json::from_str::<Value>(&s).ok()).map(|mut d| {
            d["date"] = json!(d["created_at"].as_i64().map(iso));
            d["ok"] = json!(d["error"].is_null());
            d
        }),
    }))
}

const COLS: &str = "id, name, enabled, conditions, filters, actions, frequency_minutes, created_at, (SELECT MAX(fired_at) FROM alert_fires f WHERE f.rule_id = alert_rules.id),
    (SELECT json_object('channel', channel, 'status', status, 'error', error, 'test', test, 'created_at', created_at) FROM alert_deliveries d WHERE d.rule_id = alert_rules.id ORDER BY id DESC LIMIT 1)";

/// Webhook secrets and bot tokens are shown only to callers who may change the rule.
fn mask(mut rule: Value, caller: &Caller) -> Value {
    if caller.token.has_scope("project:write") {
        return rule;
    }
    if let Some(actions) = rule.get_mut("actions").and_then(Value::as_array_mut) {
        for a in actions {
            for key in ["secret", "bot_token", "webhook_url", "url", "headers"] {
                if a.get(key).is_some() {
                    a[key] = json!("********");
                }
            }
        }
    }
    rule
}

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
    Ok(Json(Value::Array(v.into_iter().map(|r| mask(r, &caller)).collect())))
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
    Ok(Json(mask(v, &caller)))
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

/// Sends a sample alert through the rule's actions, to check a webhook. Answers with what each
/// action got back.
async fn test(State(app): State<AppState>, caller: Caller, Path((org, slug, id)): Path<(String, String, i64)>) -> Result<Json<Value>, ApiError> {
    caller.require("project:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let pid = p.id;
    let rule = app.db.call(move |c| Ok(get_rule(c, pid, id)?)).await?.ok_or_else(|| ApiError::not_found("rule not found"))?;
    let name = rule["name"].as_str().unwrap_or("").to_string();
    let base = app.config.public_url.clone();
    let alert = Alert {
        rule_id: id,
        key: "test".into(),
        rule_name: name.clone(),
        reason: "Test".into(),
        issue_id: 0,
        title: format!("Test alert from flightbox ({})", p.slug),
        description: "If you can read this, the webhook works.".into(),
        fields: vec![("Project".into(), p.slug.clone())],
        url: base.as_ref().map(|u| format!("{u}/{}/{}/settings/alerts", p.org_slug, p.slug)),
        color: 0x2D_7F_F9,
        actions: rule["actions"].as_array().cloned().unwrap_or_default(),
        data: json!({
            "event": {"event_id": "00000000000000000000000000000000", "title": "Test alert from flightbox", "level": "info", "test": true,
                      "project": p.slug, "organization": p.org_slug},
            "triggered_rule": name,
            "reason": "Test",
            "condition": "test",
        }),
    };
    let results = deliver(&app, &alert, true).await.map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    let out: Vec<Value> = results
        .iter()
        .map(|(a, d)| json!({"channel": a["type"], "target": crate::notify::target(a), "ok": d.ok(), "status": d.status, "error": d.error, "attempts": d.attempts}))
        .collect();
    Ok(Json(json!({"sent": out.iter().all(|r| r["ok"] == json!(true)), "results": out})))
}

/// The last deliveries of a rule, newest first.
async fn deliveries(State(app): State<AppState>, caller: Caller, Path((org, slug, id)): Path<(String, String, i64)>) -> Result<Json<Value>, ApiError> {
    caller.require("project:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let v = app
        .db
        .call(move |c| {
            if get_rule(c, p.id, id)?.is_none() {
                return Ok(None);
            }
            let mut st = c.prepare(
                "SELECT id, channel, target, title, status, error, attempts, duration_ms, test, created_at FROM alert_deliveries WHERE rule_id = ? ORDER BY id DESC LIMIT 50",
            )?;
            let rows = st
                .query_map([id], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?.to_string(), "channel": r.get::<_, String>(1)?, "target": r.get::<_, String>(2)?,
                        "title": r.get::<_, String>(3)?, "status": r.get::<_, Option<i64>>(4)?, "error": r.get::<_, Option<String>>(5)?,
                        "ok": r.get::<_, Option<String>>(5)?.is_none(), "attempts": r.get::<_, i64>(6)?, "durationMs": r.get::<_, i64>(7)?,
                        "test": r.get::<_, i64>(8)? == 1, "dateCreated": iso(r.get(9)?),
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(rows))
        })
        .await?
        .ok_or_else(|| ApiError::not_found("rule not found"))?;
    Ok(Json(Value::Array(v)))
}
