//! Releases as `sentry-cli releases new / set-commits / finalize / deploys` use them, plus
//! release health for the API. Shapes from Sentry's release serializer
//! (`src/sentry/api/serializers/models/release.py`) as far as sentry-cli reads them.
//!
//! `set-commits --auto`: flightbox has no repository integrations, so the repository list is
//! empty and sentry-cli falls back to reading the local git history and sending the commits
//! itself (`src/commands/releases/set_commits.rs` in sentry-cli), which is stored as is.

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::{now_ms, now_s};
use crate::process::sessions::release_health;
use crate::server::{ApiError, AppState};

use super::{Caller, iso, iso_opt, org_id, parse_iso};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/organizations/{org}/releases/", get(list_org).post(create))
        .route("/api/0/organizations/{org}/releases/{version}/", get(detail).put(update).delete(delete))
        .route("/api/0/organizations/{org}/releases/{version}/commits/", get(commits))
        .route("/api/0/organizations/{org}/releases/{version}/previous-with-commits/", get(previous_with_commits))
        .route("/api/0/organizations/{org}/releases/{version}/deploys/", get(list_deploys).post(create_deploy))
        .route("/api/0/organizations/{org}/repos/", get(|| async { Json(json!([])) }))
        .route("/api/0/projects/{org}/{project}/releases/", get(list_project))
        .route("/api/0/projects/{org}/{project}/releases/{version}/health/", get(project_release_health))
}

fn release_json(c: &Connection, release_id: i64, health_since_ms: Option<i64>) -> rusqlite::Result<Value> {
    let (version, r#ref, url, created, started, released, owner): (String, Option<String>, Option<String>, i64, Option<i64>, Option<i64>, Option<String>) =
        c.query_row(
            "SELECT version, ref, url, date_created, date_started, date_released, owner FROM releases WHERE id = ?",
            [release_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )?;
    let mut st = c.prepare(
        "SELECT p.id, p.slug, p.name, p.platform, rp.new_issues, rp.first_event, rp.last_event FROM release_projects rp
         JOIN projects p ON p.id = rp.project_id WHERE rp.release_id = ? ORDER BY p.slug",
    )?;
    let mut new_groups = 0i64;
    let mut first_event: Option<i64> = None;
    let mut last_event: Option<i64> = None;
    let rows: Vec<(i64, String, String, Option<String>, i64, Option<i64>, Option<i64>)> = st
        .query_map([release_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
        .collect::<Result<_, _>>()?;
    let mut projects = Vec::new();
    for (pid, slug, name, platform, ni, fe, le) in rows {
        new_groups += ni;
        first_event = match (first_event, fe) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        last_event = last_event.max(le);
        let mut p = json!({"id": pid, "slug": slug, "name": name, "platform": platform, "platforms": platform.map(|p| vec![p]).unwrap_or_default(), "newGroups": ni});
        if let Some(since) = health_since_ms {
            let h = release_health(c, pid, &version, None, since)?;
            p["hasHealthData"] = json!(h.sessions > 0);
            p["healthData"] = serde_json::to_value(&h).unwrap_or(Value::Null);
            add_adoption(&mut p["healthData"], &crate::process::sessions::release_adoption(c, pid, &version, None, now_ms())?);
        }
        projects.push(p);
    }
    let (commit_count, last_commit): (i64, Option<String>) = c.query_row(
        "SELECT COUNT(*), (SELECT commit_id FROM release_commits WHERE release_id = ?1 ORDER BY idx LIMIT 1) FROM release_commits WHERE release_id = ?1",
        [release_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (deploy_count, last_deploy): (i64, Option<Value>) = c.query_row(
        "SELECT COUNT(*), (SELECT json_object('id', CAST(id AS TEXT), 'environment', environment, 'name', name, 'dateFinished', date_finished)
                           FROM deploys WHERE release_id = ?1 ORDER BY date_finished DESC LIMIT 1) FROM deploys WHERE release_id = ?1",
        [release_id],
        |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.and_then(|s| serde_json::from_str(&s).ok()))),
    )?;
    let last_deploy = last_deploy.map(|mut d| {
        if let Some(t) = d.get("dateFinished").and_then(Value::as_i64) {
            d["dateFinished"] = json!(iso(t));
        }
        d
    });
    let short = version.rsplit_once('@').map(|(_, v)| v.to_string()).unwrap_or_else(|| version.clone());
    Ok(json!({
        "id": release_id,
        "version": version,
        "shortVersion": short,
        "ref": r#ref,
        "url": url,
        "status": "open",
        "dateCreated": iso(created),
        "dateStarted": iso_opt(started),
        "dateReleased": iso_opt(released),
        "owner": owner,
        "newGroups": new_groups,
        "firstEvent": iso_opt(first_event),
        "lastEvent": iso_opt(last_event),
        "commitCount": commit_count,
        "lastCommit": last_commit.map(|id| json!({"id": id})),
        "deployCount": deploy_count,
        "lastDeploy": last_deploy,
        "authors": [],
        "projects": projects,
        "data": {},
    }))
}

fn release_id(c: &Connection, org_id: i64, version: &str) -> rusqlite::Result<Option<i64>> {
    c.query_row("SELECT id FROM releases WHERE org_id = ? AND version = ?", params![org_id, version], |r| r.get(0))
        .optional()
}

/// Accepts `["slug", ...]` or `[{"slug": ...}]` / ids, as sentry-cli's `serialize_id_slug_list`.
fn project_refs(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| match p {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    Value::Object(o) => o.get("slug").or(o.get("id")).map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn link_projects(c: &Connection, org_id: i64, release_id: i64, refs: &[String]) -> Result<(), ApiError> {
    for r in refs {
        let pid: Option<i64> = c
            .query_row(
                "SELECT id FROM projects WHERE org_id = ? AND (slug = ? OR CAST(id AS TEXT) = ?)",
                params![org_id, r, r],
                |row| row.get(0),
            )
            .optional()?;
        let pid = pid.ok_or_else(|| ApiError::bad_request(format!("Invalid project ids or slugs: {r}")))?;
        c.execute(
            "INSERT INTO release_projects (release_id, project_id) VALUES (?, ?) ON CONFLICT DO NOTHING",
            params![release_id, pid],
        )?;
    }
    Ok(())
}

/// Applies the optional fields of a create/update body.
fn apply_fields(c: &Connection, release_id: i64, body: &Value) -> Result<(), ApiError> {
    if let Some(u) = body.get("url").and_then(Value::as_str) {
        c.execute("UPDATE releases SET url = ? WHERE id = ?", params![u, release_id])?;
    }
    if let Some(r) = body.get("ref").and_then(Value::as_str) {
        c.execute("UPDATE releases SET ref = ? WHERE id = ?", params![r, release_id])?;
    }
    if let Some(d) = body.get("dateStarted").and_then(Value::as_str).and_then(parse_iso) {
        c.execute("UPDATE releases SET date_started = ? WHERE id = ?", params![d, release_id])?;
    }
    match body.get("dateReleased") {
        Some(Value::String(s)) => {
            let d = parse_iso(s).ok_or_else(|| ApiError::bad_request("invalid dateReleased"))?;
            c.execute("UPDATE releases SET date_released = ? WHERE id = ?", params![d, release_id])?;
        }
        Some(Value::Null) => {
            c.execute("UPDATE releases SET date_released = NULL WHERE id = ?", [release_id])?;
        }
        _ => {}
    }
    if let Some(commits) = body.get("commits").and_then(Value::as_array) {
        c.execute("DELETE FROM release_commits WHERE release_id = ?", [release_id])?;
        c.execute("DELETE FROM release_commit_files WHERE release_id = ?", [release_id])?;
        for (i, cm) in commits.iter().enumerate() {
            let id = cm.get("id").and_then(Value::as_str).ok_or_else(|| ApiError::bad_request("commit without id"))?;
            c.execute(
                "INSERT INTO release_commits (release_id, idx, repository, commit_id, author_name, author_email, message, timestamp) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    release_id,
                    i as i64,
                    cm.get("repository").and_then(Value::as_str),
                    id,
                    cm.get("author_name").and_then(Value::as_str),
                    cm.get("author_email").and_then(Value::as_str),
                    cm.get("message").and_then(Value::as_str),
                    cm.get("timestamp").and_then(Value::as_str),
                ],
            )?;
            // The files it changed: `patch_set: [{path, type: A|M|D}]` (sentry-cli src/utils/vcs.rs).
            for f in cm.get("patch_set").and_then(Value::as_array).into_iter().flatten().take(1000) {
                if let Some(path) = f.get("path").and_then(Value::as_str) {
                    c.execute(
                        "INSERT INTO release_commit_files (release_id, idx, path, type) VALUES (?, ?, ?, ?)",
                        params![release_id, i as i64, path, f.get("type").and_then(Value::as_str)],
                    )?;
                }
            }
        }
    } else if let Some(refs) = body.get("refs").and_then(Value::as_array) {
        // Head commits only: without a repository integration there is no history to fetch.
        c.execute("DELETE FROM release_commits WHERE release_id = ?", [release_id])?;
        c.execute("DELETE FROM release_commit_files WHERE release_id = ?", [release_id])?;
        for (i, r) in refs.iter().enumerate() {
            if let Some(id) = r.get("commit").and_then(Value::as_str) {
                c.execute(
                    "INSERT INTO release_commits (release_id, idx, repository, commit_id) VALUES (?, ?, ?, ?)",
                    params![release_id, i as i64, r.get("repository").and_then(Value::as_str), id],
                )?;
            }
        }
    }
    Ok(())
}

async fn create(State(app): State<AppState>, caller: Caller, Path(org): Path<String>, Json(body): Json<Value>) -> Result<Response, ApiError> {
    caller.require("project:releases")?;
    let oid = org_id(&app, &caller, &org).await?;
    let version = body
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.contains('/') && *v != "." && *v != ".." && v.len() <= 200)
        .ok_or_else(|| ApiError::bad_request("invalid version"))?
        .to_string();
    let refs = project_refs(body.get("projects"));
    if refs.is_empty() {
        return Err(ApiError::bad_request("projects: This field is required."));
    }
    let (status, json) = app
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let existing = release_id(&tx, oid, &version)?;
            let id = match existing {
                Some(id) => id,
                None => {
                    tx.execute(
                        "INSERT INTO releases (org_id, version, date_created) VALUES (?, ?, ?)",
                        params![oid, version, now_s()],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            let r = (|| -> Result<Value, ApiError> {
                link_projects(&tx, oid, id, &refs)?;
                apply_fields(&tx, id, &body)?;
                Ok(release_json(&tx, id, None)?)
            })();
            match r {
                Ok(v) => {
                    tx.commit()?;
                    // 208 like Sentry when the release already existed.
                    Ok(Ok((if existing.is_some() { StatusCode::ALREADY_REPORTED } else { StatusCode::CREATED }, v)))
                }
                Err(e) => Ok(Err(e)),
            }
        })
        .await??;
    Ok((status, Json(json)).into_response())
}

#[derive(Deserialize, Default)]
struct ListQuery {
    query: Option<String>,
    per_page: Option<i64>,
    environment: Option<String>,
    #[serde(rename = "statsPeriod")]
    stats_period: Option<String>,
}

/// `24h`, `14d`, `90m` → milliseconds.
/// Adoption in Sentry's field names (src/sentry/api/serializers/models/release.py).
fn add_adoption(health: &mut Value, a: &crate::process::sessions::Adoption) {
    health["adoption"] = json!(a.adoption);
    health["sessionsAdoption"] = json!(a.sessions_adoption);
    health["totalUsers24h"] = json!(a.users_24h);
    health["totalSessions24h"] = json!(a.sessions_24h);
    health["totalProjectUsers24h"] = json!(a.project_users_24h);
    health["totalProjectSessions24h"] = json!(a.project_sessions_24h);
}

pub fn period_ms(p: Option<&str>, default_ms: i64) -> i64 {
    let Some(p) = p else { return default_ms };
    let (n, unit) = p.split_at(p.len().saturating_sub(1));
    let Ok(n) = n.parse::<i64>() else { return default_ms };
    match unit {
        "m" => n * 60_000,
        "h" => n * 3_600_000,
        "d" => n * 86_400_000,
        "w" => n * 7 * 86_400_000,
        _ => default_ms,
    }
}

async fn list_org(State(app): State<AppState>, caller: Caller, Path(org): Path<String>, Query(q): Query<ListQuery>) -> Result<Json<Value>, ApiError> {
    let oid = org_id(&app, &caller, &org).await?;
    list(&app, oid, None, q).await
}

async fn list_project(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = super::project(&app, &caller, &org, &slug).await?;
    list(&app, p.org_id, Some(p.id), q).await
}

async fn list(app: &AppState, oid: i64, project_id: Option<i64>, q: ListQuery) -> Result<Json<Value>, ApiError> {
    let query = q.query.unwrap_or_default();
    let limit = q.per_page.unwrap_or(100).clamp(1, 1000);
    let since = now_ms() - period_ms(q.stats_period.as_deref(), 14 * 86_400_000);
    let rows = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT r.id FROM releases r WHERE r.org_id = ? AND (? = '' OR r.version LIKE '%' || ? || '%')
                 AND (? IS NULL OR EXISTS (SELECT 1 FROM release_projects rp WHERE rp.release_id = r.id AND rp.project_id = ?))
                 ORDER BY r.date_created DESC, r.id DESC LIMIT ?",
            )?;
            let ids: Vec<i64> = st.query_map(params![oid, query, query, project_id, project_id, limit], |r| r.get(0))?.collect::<Result<_, _>>()?;
            let mut out = Vec::new();
            for id in ids {
                out.push(release_json(c, id, Some(since))?);
            }
            Ok(out)
        })
        .await?;
    let _ = q.environment;
    Ok(Json(Value::Array(rows)))
}

async fn detail(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, version)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let oid = org_id(&app, &caller, &org).await?;
    let since = now_ms() - period_ms(q.stats_period.as_deref(), 90 * 86_400_000);
    let v = app
        .db
        .call(move |c| match release_id(c, oid, &version)? {
            Some(id) => Ok(Some(release_json(c, id, Some(since))?)),
            None => Ok(None),
        })
        .await?
        .ok_or_else(|| ApiError::not_found("The requested resource does not exist"))?;
    Ok(Json(v))
}

async fn update(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, version)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    caller.require("project:releases")?;
    let oid = org_id(&app, &caller, &org).await?;
    let refs = project_refs(body.get("projects"));
    let v = app
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let Some(id) = release_id(&tx, oid, &version)? else { return Ok(Err(ApiError::not_found("The requested resource does not exist"))) };
            let r = (|| -> Result<Value, ApiError> {
                link_projects(&tx, oid, id, &refs)?;
                apply_fields(&tx, id, &body)?;
                Ok(release_json(&tx, id, None)?)
            })();
            if r.is_ok() {
                tx.commit()?;
            }
            Ok(r)
        })
        .await??;
    Ok(Json(v))
}

async fn delete(State(app): State<AppState>, caller: Caller, Path((org, version)): Path<(String, String)>) -> Result<Response, ApiError> {
    caller.require("project:releases")?;
    let oid = org_id(&app, &caller, &org).await?;
    let n = app
        .db
        .call(move |c| Ok(c.execute("DELETE FROM releases WHERE org_id = ? AND version = ?", params![oid, version])?))
        .await?;
    if n == 0 {
        return Err(ApiError::not_found("The requested resource does not exist"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn commits(State(app): State<AppState>, caller: Caller, Path((org, version)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    let oid = org_id(&app, &caller, &org).await?;
    let v = app
        .db
        .call(move |c| {
            let Some(id) = release_id(c, oid, &version)? else { return Ok(None) };
            let mut st = c.prepare(
                "SELECT commit_id, repository, author_name, author_email, message, timestamp FROM release_commits WHERE release_id = ? ORDER BY idx",
            )?;
            let rows = st
                .query_map([id], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "repository": {"name": r.get::<_, Option<String>>(1)?},
                        "author": {"name": r.get::<_, Option<String>>(2)?, "email": r.get::<_, Option<String>>(3)?},
                        "message": r.get::<_, Option<String>>(4)?,
                        "dateCreated": r.get::<_, Option<String>>(5)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(rows))
        })
        .await?
        .ok_or_else(|| ApiError::not_found("The requested resource does not exist"))?;
    Ok(Json(Value::Array(v)))
}

async fn previous_with_commits(State(app): State<AppState>, caller: Caller, Path((org, version)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    let oid = org_id(&app, &caller, &org).await?;
    let v = app
        .db
        .call(move |c| {
            let created: Option<i64> = c
                .query_row("SELECT date_created FROM releases WHERE org_id = ? AND version = ?", params![oid, version], |r| r.get(0))
                .optional()?;
            let created = created.unwrap_or(i64::MAX);
            let prev: Option<i64> = c
                .query_row(
                    "SELECT r.id FROM releases r WHERE r.org_id = ? AND r.version != ? AND r.date_created <= ?
                     AND EXISTS (SELECT 1 FROM release_commits rc WHERE rc.release_id = r.id) ORDER BY r.date_created DESC, r.id DESC LIMIT 1",
                    params![oid, version, created],
                    |r| r.get(0),
                )
                .optional()?;
            match prev {
                Some(id) => Ok(release_json(c, id, None)?),
                None => Ok(json!({})),
            }
        })
        .await?;
    Ok(Json(v))
}

fn deploy_json(id: i64, env: &str, name: Option<String>, url: Option<String>, started: Option<i64>, finished: i64) -> Value {
    json!({"id": id.to_string(), "environment": env, "name": name, "url": url, "dateStarted": iso_opt(started), "dateFinished": iso(finished)})
}

async fn create_deploy(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, version)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    caller.require("project:releases")?;
    let oid = org_id(&app, &caller, &org).await?;
    let env = body
        .get("environment")
        .and_then(Value::as_str)
        .filter(|e| !e.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("environment: This field is required."))?
        .to_string();
    let v = app
        .db
        .call(move |c| {
            let Some(rid) = release_id(c, oid, &version)? else { return Ok(Err(ApiError::not_found("The requested resource does not exist"))) };
            let name = body.get("name").and_then(Value::as_str).map(str::to_string);
            let url = body.get("url").and_then(Value::as_str).map(str::to_string);
            let started = body.get("dateStarted").and_then(Value::as_str).and_then(parse_iso);
            let finished = body.get("dateFinished").and_then(Value::as_str).and_then(parse_iso).unwrap_or_else(now_s);
            c.execute(
                "INSERT INTO deploys (release_id, environment, name, url, date_started, date_finished) VALUES (?, ?, ?, ?, ?, ?)",
                params![rid, env, name, url, started, finished],
            )?;
            Ok(Ok(deploy_json(c.last_insert_rowid(), &env, name, url, started, finished)))
        })
        .await??;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

async fn list_deploys(State(app): State<AppState>, caller: Caller, Path((org, version)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    let oid = org_id(&app, &caller, &org).await?;
    let v = app
        .db
        .call(move |c| {
            let Some(rid) = release_id(c, oid, &version)? else { return Ok(None) };
            let mut st = c.prepare("SELECT id, environment, name, url, date_started, date_finished FROM deploys WHERE release_id = ? ORDER BY date_finished DESC")?;
            let rows = st
                .query_map([rid], |r| Ok(deploy_json(r.get(0)?, &r.get::<_, String>(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(rows))
        })
        .await?
        .ok_or_else(|| ApiError::not_found("The requested resource does not exist"))?;
    Ok(Json(Value::Array(v)))
}

/// Release health of one project and release: sessions, crash-free sessions and users.
async fn project_release_health(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug, version)): Path<(String, String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = super::project(&app, &caller, &org, &slug).await?;
    let since = now_ms() - period_ms(q.stats_period.as_deref(), 90 * 86_400_000);
    let env = q.environment.clone();
    let pid = p.id;
    let h = app
        .db
        .call(move |c| {
            let h = release_health(c, pid, &version, env.as_deref(), since)?;
            let mut v = serde_json::to_value(h).unwrap_or(Value::Null);
            add_adoption(&mut v, &crate::process::sessions::release_adoption(c, pid, &version, env.as_deref(), now_ms())?);
            Ok(v)
        })
        .await?;
    Ok(Json(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods() {
        assert_eq!(period_ms(Some("24h"), 0), 86_400_000);
        assert_eq!(period_ms(Some("14d"), 0), 14 * 86_400_000);
        assert_eq!(period_ms(Some("bad"), 5), 5);
        assert_eq!(period_ms(None, 7), 7);
    }

    #[test]
    fn project_ref_shapes() {
        assert_eq!(project_refs(Some(&json!(["a", {"slug": "b"}, 3]))), vec!["a", "b", "3"]);
    }
}
