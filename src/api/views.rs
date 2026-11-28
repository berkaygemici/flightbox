//! Saved issue searches: Sentry's issue views (`/organizations/{org}/group-search-views/`,
//! src/sentry/issues/endpoints/organization_group_search_views.py and ..._details.py,
//! ..._details_starred.py). A view is a named search (query, sort, projects, environments, time
//! filter) shared with the whole organization; each member stars the views they want as tabs, in
//! their own order. Only the creator or an admin changes or deletes a view.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::now_s;
use crate::server::{ApiError, AppState};

use super::{Caller, iso, org_id};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/organizations/{org}/group-search-views/", get(list).post(create))
        .route("/api/0/organizations/{org}/group-search-views/starred/", get(starred))
        .route("/api/0/organizations/{org}/group-search-views/{id}/", get(detail).put(update).delete(remove))
        .route("/api/0/organizations/{org}/group-search-views/{id}/starred/", post(star))
}

/// Sentry's sort keys for issue lists (SORT_LITERALS).
const SORTS: [&str; 5] = ["date", "new", "freq", "user", "trends"];

fn user_of(caller: &Caller) -> Result<i64, ApiError> {
    caller.require("org:read")?;
    // Views belong to a person; organization tokens cannot have them (Sentry's require_user).
    caller.token.user_id.ok_or_else(|| ApiError::bad_request("saved views need a user token"))
}

struct ViewInput {
    name: String,
    query: String,
    sort: String,
    projects: Vec<i64>,
    all_projects: bool,
    environments: Vec<String>,
    time_filters: Value,
}

fn validate(c: &Connection, org: i64, b: &Value) -> Result<ViewInput, ApiError> {
    let name = b.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if name.is_empty() || name.chars().count() > 128 {
        return Err(ApiError::bad_request("name is required (at most 128 characters)"));
    }
    let query = b.get("query").and_then(Value::as_str).unwrap_or("").trim();
    if query.len() > 4000 {
        return Err(ApiError::bad_request("query is too long"));
    }
    // The query must parse, so a saved view never breaks the issue list later.
    super::search::compile(&super::search::tokenize(query), now_s(), Some("0")).map_err(|e| ApiError::bad_request(format!("query: {e}")))?;
    let sort = b.get("querySort").and_then(Value::as_str).unwrap_or("date");
    if !SORTS.contains(&sort) {
        return Err(ApiError::bad_request(format!("querySort must be one of {}", SORTS.join(", "))));
    }
    let projects: Vec<i64> = match b.get("projects") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(a)) => a
            .iter()
            .map(|p| p.as_i64().or_else(|| p.as_str().and_then(|s| s.parse().ok())).ok_or_else(|| ApiError::bad_request("projects must be project ids")))
            .collect::<Result<_, _>>()?,
        _ => return Err(ApiError::bad_request("projects must be a list")),
    };
    for p in &projects {
        let ok: bool = c
            .query_row("SELECT 1 FROM projects WHERE id = ? AND org_id = ?", params![p, org], |_| Ok(true))
            .optional()
            .map_err(anyhow::Error::from)?
            .unwrap_or(false);
        if !ok {
            return Err(ApiError::bad_request(format!("unknown project {p}")));
        }
    }
    let environments: Vec<String> = b
        .get("environments")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let time_filters = b.get("timeFilters").cloned().filter(Value::is_object).unwrap_or_else(|| json!({"period": "14d"}));
    Ok(ViewInput {
        name: name.to_string(),
        query: query.to_string(),
        sort: sort.to_string(),
        all_projects: b.get("isAllProjects").and_then(Value::as_bool).unwrap_or(false),
        projects,
        environments,
        time_filters,
    })
}

const COLS: &str = "v.id, v.name, v.query, v.query_sort, v.projects, v.all_projects, v.environments, v.time_filters, v.created_at, v.updated_at,
     u.id, u.name, u.email, s.position, (SELECT COUNT(*) FROM saved_view_stars x WHERE x.view_id = v.id)";

fn view_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let parse = |i: usize| -> rusqlite::Result<Value> { Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or(Value::Null)) };
    let creator = match r.get::<_, Option<i64>>(10)? {
        Some(id) => json!({"id": id.to_string(), "name": r.get::<_, String>(11)?, "email": r.get::<_, String>(12)?}),
        None => Value::Null,
    };
    let projects: Vec<String> = parse(4)?.as_array().into_iter().flatten().filter_map(Value::as_i64).map(|p| p.to_string()).collect();
    Ok(json!({
        "id": r.get::<_, i64>(0)?.to_string(),
        "name": r.get::<_, String>(1)?,
        "query": r.get::<_, String>(2)?,
        "querySort": r.get::<_, String>(3)?,
        "projects": projects,
        "isAllProjects": r.get::<_, bool>(5)?,
        "environments": parse(6)?,
        "timeFilters": parse(7)?,
        "dateCreated": iso(r.get(8)?),
        "dateUpdated": iso(r.get(9)?),
        "createdBy": creator,
        "visibility": "organization",
        "starred": r.get::<_, Option<i64>>(13)?.is_some(),
        "stars": r.get::<_, i64>(14)?,
    }))
}

fn load(c: &Connection, org: i64, user: i64, id: i64) -> rusqlite::Result<Option<Value>> {
    c.query_row(
        &format!("SELECT {COLS} FROM saved_views v LEFT JOIN users u ON u.id = v.user_id LEFT JOIN saved_view_stars s ON s.view_id = v.id AND s.user_id = ?1 WHERE v.org_id = ?2 AND v.id = ?3"),
        params![user, org, id],
        view_json,
    )
    .optional()
}

#[derive(Deserialize)]
struct ListQuery {
    query: Option<String>,
}

/// All of the organization's views, the caller's starred ones first in their order, then by name.
/// `?query=` searches names and queries without regard to case.
async fn list(State(app): State<AppState>, caller: Caller, Path(org): Path<String>, Query(q): Query<ListQuery>) -> Result<Json<Value>, ApiError> {
    let user = user_of(&caller)?;
    let org = org_id(&app, &caller, &org).await?;
    let needle = q.query.unwrap_or_default().to_lowercase();
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLS} FROM saved_views v LEFT JOIN users u ON u.id = v.user_id LEFT JOIN saved_view_stars s ON s.view_id = v.id AND s.user_id = ?1
                 WHERE v.org_id = ?2 AND (?3 = '' OR instr(lower(v.name), ?3) > 0 OR instr(lower(v.query), ?3) > 0)
                 ORDER BY s.position IS NULL, s.position, lower(v.name), v.id"
            ))?;
            Ok(st.query_map(params![user, org, needle], view_json)?.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn starred(State(app): State<AppState>, caller: Caller, Path(org): Path<String>) -> Result<Json<Value>, ApiError> {
    let user = user_of(&caller)?;
    let org = org_id(&app, &caller, &org).await?;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLS} FROM saved_views v LEFT JOIN users u ON u.id = v.user_id JOIN saved_view_stars s ON s.view_id = v.id AND s.user_id = ?1
                 WHERE v.org_id = ?2 ORDER BY s.position, v.id"
            ))?;
            Ok(st.query_map(params![user, org], view_json)?.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn detail(State(app): State<AppState>, caller: Caller, Path((org, id)): Path<(String, i64)>) -> Result<Json<Value>, ApiError> {
    let user = user_of(&caller)?;
    let org = org_id(&app, &caller, &org).await?;
    app.db
        .call(move |c| Ok(load(c, org, user, id)?))
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("view not found"))
}

/// Puts the view at `position` (or last) among the user's starred views, shifting the others.
fn set_star(c: &Connection, user: i64, view: i64, starred: bool, position: Option<i64>) -> rusqlite::Result<()> {
    c.execute("DELETE FROM saved_view_stars WHERE user_id = ? AND view_id = ?", params![user, view])?;
    // Renumber so positions stay 0..n-1.
    let mut ids: Vec<i64> = {
        let mut st = c.prepare("SELECT s.view_id FROM saved_view_stars s WHERE s.user_id = ? ORDER BY s.position, s.view_id")?;
        st.query_map([user], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    if starred {
        let at = position.map(|p| p.clamp(0, ids.len() as i64) as usize).unwrap_or(ids.len());
        ids.insert(at, view);
    }
    c.execute("DELETE FROM saved_view_stars WHERE user_id = ?", [user])?;
    for (i, v) in ids.iter().enumerate() {
        c.execute("INSERT INTO saved_view_stars (user_id, view_id, position) VALUES (?, ?, ?)", params![user, v, i as i64])?;
    }
    Ok(())
}

async fn create(State(app): State<AppState>, caller: Caller, Path(org): Path<String>, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let user = user_of(&caller)?;
    let org = org_id(&app, &caller, &org).await?;
    let v = app
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let input = match validate(&tx, org, &body) {
                Ok(i) => i,
                Err(e) => return Ok(Err(e)),
            };
            let now = now_s();
            tx.execute(
                "INSERT INTO saved_views (org_id, user_id, name, query, query_sort, projects, all_projects, environments, time_filters, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    org, user, input.name, input.query, input.sort, json!(input.projects).to_string(), input.all_projects,
                    json!(input.environments).to_string(), input.time_filters.to_string(), now, now
                ],
            )?;
            let id = tx.last_insert_rowid();
            if body.get("starred").and_then(Value::as_bool).unwrap_or(false) {
                set_star(&tx, user, id, true, None)?;
            }
            let v = load(&tx, org, user, id)?;
            tx.commit()?;
            Ok(Ok(v))
        })
        .await??;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

/// The creator or an organization admin (Sentry's GroupSearchViewPermission).
fn may_edit(c: &Connection, caller: &Caller, org: i64, id: i64) -> Result<(), ApiError> {
    let owner: Option<Option<i64>> = c
        .query_row("SELECT user_id FROM saved_views WHERE id = ? AND org_id = ?", params![id, org], |r| r.get(0))
        .optional()
        .map_err(anyhow::Error::from)?;
    let Some(owner) = owner else { return Err(ApiError::not_found("view not found")) };
    if owner == caller.token.user_id || caller.token.has_scope("org:admin") || caller.token.has_scope("org:write") {
        Ok(())
    } else {
        Err(ApiError::forbidden("only the view's creator or an admin can change it"))
    }
}

async fn update(State(app): State<AppState>, caller: Caller, Path((org, id)): Path<(String, i64)>, Json(body): Json<Value>) -> Result<Json<Value>, ApiError> {
    let user = user_of(&caller)?;
    let org = org_id(&app, &caller, &org).await?;
    let v = app
        .db
        .call(move |c| {
            if let Err(e) = may_edit(c, &caller, org, id) {
                return Ok(Err(e));
            }
            let input = match validate(c, org, &body) {
                Ok(i) => i,
                Err(e) => return Ok(Err(e)),
            };
            c.execute(
                "UPDATE saved_views SET name = ?, query = ?, query_sort = ?, projects = ?, all_projects = ?, environments = ?, time_filters = ?, updated_at = ? WHERE id = ?",
                params![
                    input.name, input.query, input.sort, json!(input.projects).to_string(), input.all_projects,
                    json!(input.environments).to_string(), input.time_filters.to_string(), now_s(), id
                ],
            )?;
            Ok(Ok(load(c, org, user, id)?))
        })
        .await??;
    v.map(Json).ok_or_else(|| ApiError::not_found("view not found"))
}

async fn remove(State(app): State<AppState>, caller: Caller, Path((org, id)): Path<(String, i64)>) -> Result<Response, ApiError> {
    user_of(&caller)?;
    let org = org_id(&app, &caller, &org).await?;
    app.db
        .call(move |c| {
            if let Err(e) = may_edit(c, &caller, org, id) {
                return Ok(Err(e));
            }
            // Stars go with the view (ON DELETE CASCADE).
            c.execute("DELETE FROM saved_views WHERE id = ?", [id])?;
            Ok(Ok(()))
        })
        .await??;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `{"starred": bool, "position"?: n}` for the caller (..._details_starred.py).
async fn star(State(app): State<AppState>, caller: Caller, Path((org, id)): Path<(String, i64)>, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let user = user_of(&caller)?;
    let org = org_id(&app, &caller, &org).await?;
    let starred = body.get("starred").and_then(Value::as_bool).ok_or_else(|| ApiError::bad_request("starred is required"))?;
    let position = body.get("position").and_then(Value::as_i64);
    if !starred && position.is_some() {
        return Err(ApiError::bad_request("position is only allowed when starring a view"));
    }
    let found = app
        .db
        .call(move |c| {
            if load(c, org, user, id)?.is_none() {
                return Ok(false);
            }
            let tx = c.transaction()?;
            set_star(&tx, user, id, starred, position)?;
            tx.commit()?;
            Ok(true)
        })
        .await?;
    if !found {
        return Err(ApiError::not_found("view not found"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
