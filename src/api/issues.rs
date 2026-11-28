//! Issues and events: list/search, detail, state changes (resolve, resolve in release / next
//! release, ignore with conditions, merge, delete), events of an issue, event detail in Sentry's
//! shape (`entries`), tags, attachments, user feedback and outcome stats.

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::{ProjectRow, now_s, unpack};
use crate::process::issues::{add_activity, release_cmp};
use crate::server::{ApiError, AppState};

use super::search::{compile, parse_short_id, short_id, tokenize};
use super::{Caller, iso, project};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/projects/{org}/{project}/issues/", get(list_project_issues).put(bulk_update).delete(bulk_delete))
        .route("/api/0/organizations/{org}/issues/{issue}/", get(issue_detail).put(issue_update).delete(issue_delete))
        .route("/api/0/organizations/{org}/issues/{issue}/events/", get(issue_events))
        .route("/api/0/organizations/{org}/issues/{issue}/events/{event}/", get(issue_event))
        .route("/api/0/projects/{org}/{project}/tags/", get(project_tags))
        .route("/api/0/projects/{org}/{project}/tags/{key}/values/", get(project_tag_values))
        .route("/api/0/organizations/{org}/issues/{issue}/tags/", get(issue_tags))
        .route("/api/0/organizations/{org}/issues/{issue}/tags/{key}/values/", get(issue_tag_values))
        .route("/api/0/organizations/{org}/issues/{issue}/user-feedback/", get(issue_feedback))
        .route("/api/0/organizations/{org}/issues/{issue}/external-links/", get(list_links).post(create_link))
        .route("/api/0/organizations/{org}/issues/{issue}/external-links/{link}/", axum::routing::delete(delete_link))
        .route("/api/0/organizations/{org}/issues/{issue}/comments/", get(list_notes).post(create_note))
        .route("/api/0/organizations/{org}/issues/{issue}/notes/", get(list_notes).post(create_note))
        .route("/api/0/organizations/{org}/issues/{issue}/comments/{note}/", axum::routing::put(update_note).delete(delete_note))
        .route("/api/0/organizations/{org}/issues/{issue}/notes/{note}/", axum::routing::put(update_note).delete(delete_note))
        .route("/api/0/projects/{org}/{project}/events/{event}/", get(project_event))
        .route("/api/0/projects/{org}/{project}/events/{event}/attachments/", get(event_attachments))
        .route("/api/0/projects/{org}/{project}/events/{event}/attachments/{id}/", get(attachment_download))
        .route("/api/0/projects/{org}/{project}/user-feedback/", get(project_feedback))
        .route("/api/0/projects/{org}/{project}/stats/", get(project_stats))
        .route("/api/0/projects/{org}/{project}/environments/", get(project_environments))
        .route("/api/0/projects/{org}/{project}/events/", get(project_events))
        .route("/api/0/projects/{org}/{project}/overview/", get(project_overview))
}

const ISSUE_COLS: &str = "i.id, i.short_id, i.title, i.culprit, i.level, i.type, i.platform, i.metadata, i.status, i.substatus,
    i.resolution, i.resolved_in_release, i.resolved_at, i.ignore_until, i.ignore_count, i.ignore_window, i.ignore_user_count,
    i.first_seen, i.last_seen, i.times_seen, i.users_seen, i.first_release, i.last_release, i.is_crash, i.grouping, i.project_id,
    i.assignee_id, i.priority";

/// An issue's priority when nobody set one: crashes and fatal events high, errors medium, the
/// rest low. Used in JSON and in `issue.priority:` searches alike.
pub const DEFAULT_PRIORITY_SQL: &str =
    "COALESCE(i.priority, CASE WHEN i.is_crash = 1 OR i.level = 'fatal' THEN 'high' WHEN i.level = 'error' THEN 'medium' ELSE 'low' END)";

fn default_priority(level: &str, is_crash: bool) -> &'static str {
    if is_crash || level == "fatal" {
        "high"
    } else if level == "error" {
        "medium"
    } else {
        "low"
    }
}

/// An assignee as Sentry's ActorSerializer shows one: `{type, id, name, email}`.
fn actor_json(c: &Connection, user_id: Option<i64>) -> rusqlite::Result<Value> {
    let Some(uid) = user_id else { return Ok(Value::Null) };
    Ok(c.query_row("SELECT name, email FROM users WHERE id = ?", [uid], |r| {
        let email: String = r.get(1)?;
        let name: Option<String> = r.get(0)?;
        Ok(json!({"type": "user", "id": uid.to_string(), "name": name.filter(|n| !n.is_empty()).unwrap_or_else(|| email.clone()), "email": email}))
    })
    .optional()?
    .unwrap_or(Value::Null))
}

fn issue_json(c: &Connection, p: &ProjectRow, r: &rusqlite::Row, stats_period: &str) -> rusqlite::Result<Value> {
    let id: i64 = r.get(0)?;
    let status: String = r.get(8)?;
    let resolution: Option<String> = r.get(10)?;
    let mut status_details = json!({});
    if status == "resolved" {
        match resolution.as_deref() {
            Some("in_release") => status_details["inRelease"] = json!(r.get::<_, Option<String>>(11)?),
            Some("in_next_release") => status_details["inNextRelease"] = json!(true),
            _ => {}
        }
    }
    if status == "ignored" {
        if let Some(u) = r.get::<_, Option<i64>>(13)? {
            status_details["ignoreUntil"] = json!(iso(u));
        }
        if let Some(n) = r.get::<_, Option<i64>>(14)? {
            status_details["ignoreCount"] = json!(n);
            status_details["ignoreWindow"] = json!(r.get::<_, Option<i64>>(15)?);
        }
        if let Some(n) = r.get::<_, Option<i64>>(16)? {
            status_details["ignoreUserCount"] = json!(n);
        }
    }
    let stats = issue_stats(c, id, stats_period)?;
    let level: String = r.get(4)?;
    let is_crash = r.get::<_, i64>(23)? == 1;
    let priority = r.get::<_, Option<String>>(27)?.unwrap_or_else(|| default_priority(&level, is_crash).to_string());
    let assigned = actor_json(c, r.get(26)?)?;
    let comments: i64 = c.query_row("SELECT COUNT(*) FROM issue_activity WHERE issue_id = ? AND type = 'note'", [id], |r| r.get(0))?;
    let annotations = {
        let mut st = c.prepare_cached("SELECT id, url, title FROM issue_links WHERE issue_id = ? ORDER BY id")?;
        st.query_map([id], |r| {
            let url: String = r.get(1)?;
            Ok(json!({"id": r.get::<_, i64>(0)?.to_string(), "url": url, "displayName": r.get::<_, Option<String>>(2)?.unwrap_or_else(|| link_label(&url))}))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };
    Ok(json!({
        "id": id.to_string(),
        "shortId": short_id(&p.slug, r.get(1)?),
        "title": r.get::<_, String>(2)?,
        "culprit": r.get::<_, Option<String>>(3)?,
        "level": r.get::<_, String>(4)?,
        "type": r.get::<_, String>(5)?,
        "issueType": "error",
        "issueCategory": "error",
        "platform": r.get::<_, Option<String>>(6)?,
        "metadata": serde_json::from_str::<Value>(&r.get::<_, String>(7)?).unwrap_or(Value::Null),
        "status": if status == "ignored" { "ignored".to_string() } else { status.clone() },
        "substatus": r.get::<_, Option<String>>(9)?,
        "statusDetails": status_details,
        "isCrash": r.get::<_, i64>(23)? == 1,
        "firstSeen": iso(r.get(17)?),
        "lastSeen": iso(r.get(18)?),
        "count": r.get::<_, i64>(19)?.to_string(),
        "userCount": r.get::<_, i64>(20)?,
        "firstRelease": r.get::<_, Option<String>>(21)?.map(|v| json!({"version": v})),
        "lastRelease": r.get::<_, Option<String>>(22)?.map(|v| json!({"version": v})),
        "grouping": serde_json::from_str::<Value>(&r.get::<_, String>(24)?).unwrap_or(Value::Null),
        "project": {"id": p.id.to_string(), "slug": p.slug, "name": p.name, "platform": p.platform},
        "stats": { stats_period: stats },
        "isPublic": false,
        "hasSeen": false,
        "isBookmarked": false,
        "isSubscribed": false,
        "assignedTo": assigned,
        "priority": priority,
        "annotations": annotations,
        "numComments": comments,
    }))
}

/// `[[timestamp, count], ...]`: 24 hourly buckets for `24h`, 14 daily ones for `14d`.
fn issue_stats(c: &Connection, issue_id: i64, period: &str) -> rusqlite::Result<Value> {
    let now = now_s();
    let (bucket, n) = if period == "14d" { (86400, 14) } else { (3600, 24) };
    let end = now / bucket * bucket;
    let start = end - bucket * (n - 1);
    let mut counts = vec![0i64; n as usize];
    let mut st = c.prepare_cached("SELECT hour, events FROM issue_hourly WHERE issue_id = ? AND hour >= ?")?;
    let rows = st.query_map(params![issue_id, start], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
    for row in rows {
        let (h, e) = row?;
        let idx = ((h - start) / bucket) as usize;
        if idx < counts.len() {
            counts[idx] += e;
        }
    }
    Ok(Value::Array(counts.iter().enumerate().map(|(i, c)| json!([start + i as i64 * bucket, c])).collect()))
}

#[derive(Deserialize, Default)]
struct ListQuery {
    query: Option<String>,
    sort: Option<String>,
    limit: Option<i64>,
    cursor: Option<String>,
    #[serde(rename = "statsPeriod")]
    stats_period: Option<String>,
    #[serde(rename = "groupStatsPeriod")]
    group_stats_period: Option<String>,
}

/// `environment` may be repeated, so it is read from the raw query.
pub(crate) fn query_values(raw: &Option<String>, key: &str) -> Vec<String> {
    raw.as_deref()
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .filter(|(k, _)| *k == key)
        .filter_map(|(_, v)| crate::auth::percent_decode(v))
        .filter(|v| !v.is_empty())
        .collect()
}

fn latest_release(c: &Connection, project_id: i64) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT r.version FROM releases r JOIN release_projects rp ON rp.release_id = r.id WHERE rp.project_id = ? ORDER BY r.date_created DESC, r.id DESC LIMIT 1",
        [project_id],
        |r| r.get(0),
    )
    .optional()
}

fn link_header(base: &str, offset: i64, limit: i64, has_more: bool) -> String {
    let prev = (offset - limit).max(0);
    format!(
        "<{base}cursor=0:{prev}:1>; rel=\"previous\"; results=\"{}\"; cursor=\"0:{prev}:1\", <{base}cursor=0:{next}:0>; rel=\"next\"; results=\"{has_more}\"; cursor=\"0:{next}:0\"",
        offset > 0,
        next = offset + limit
    )
}

/// Runs the issue search and returns the matching ids (for listing and bulk changes).
fn search_ids(c: &Connection, p: &ProjectRow, query: Option<&str>, envs: &[String], since: Option<i64>, sort: &str, limit: i64, offset: i64) -> Result<Vec<i64>, ApiError> {
    // Sentry's default issue query.
    let q = query.unwrap_or("is:unresolved");
    let latest = latest_release(c, p.id)?;
    let compiled = compile(&tokenize(q), now_s(), latest.as_deref()).map_err(ApiError::bad_request)?;
    let mut sql = String::from("SELECT i.id FROM issues i WHERE i.project_id = ? AND i.merged_into IS NULL");
    let mut params: Vec<SqlValue> = vec![p.id.into()];
    for cl in &compiled.clauses {
        sql.push_str(" AND ");
        sql.push_str(cl);
    }
    params.extend(compiled.params);
    if !envs.is_empty() {
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM issue_tags t WHERE t.issue_id = i.id AND t.key = 'environment' AND t.value IN ({}))",
            vec!["?"; envs.len()].join(",")
        ));
        params.extend(envs.iter().map(|e| SqlValue::from(e.clone())));
    }
    if let Some(s) = since {
        sql.push_str(" AND i.last_seen >= ?");
        params.push(s.into());
    }
    let order = match sort {
        "new" => "i.first_seen DESC",
        "freq" => "i.times_seen DESC",
        "user" => "i.users_seen DESC",
        // Crashes first, then what happened most in the last day.
        "priority" | "trends" => {
            "i.is_crash DESC, (SELECT COALESCE(SUM(events), 0) FROM issue_hourly h WHERE h.issue_id = i.id AND h.hour >= strftime('%s','now') - 86400) DESC, i.last_seen DESC"
        }
        _ => "i.last_seen DESC",
    };
    sql.push_str(&format!(" ORDER BY {order}, i.id DESC LIMIT ? OFFSET ?"));
    params.push(limit.into());
    params.push(offset.into());
    let mut st = c.prepare(&sql)?;
    let ids = st.query_map(params_from_iter(params), |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(ids)
}

fn load_issue_json(c: &Connection, p: &ProjectRow, id: i64, stats_period: &str) -> rusqlite::Result<Option<Value>> {
    c.query_row(&format!("SELECT {ISSUE_COLS} FROM issues i WHERE i.id = ?"), [id], |r| issue_json(c, p, r, stats_period))
        .optional()
}

async fn list_project_issues(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let p = project(&app, &caller, &org, &slug).await?;
    caller.require("event:read")?;
    let envs = query_values(&raw, "environment");
    let limit = q.limit.unwrap_or(25).clamp(1, 100);
    let offset = q
        .cursor
        .as_deref()
        .and_then(|c| c.split(':').nth(1))
        .and_then(|o| o.parse::<i64>().ok())
        .unwrap_or(0)
        .max(0);
    let since = match q.stats_period.as_deref() {
        Some("") | None => None,
        Some(sp) => Some(now_s() - super::releases::period_ms(Some(sp), 14 * 86_400_000) / 1000),
    };
    let sort = q.sort.clone().unwrap_or_else(|| "date".into());
    let gsp = q.group_stats_period.clone().unwrap_or_else(|| "24h".into());
    let query = with_me(q.query.clone(), caller.token.user_id);
    let p2 = p.clone();
    let (items, more) = app
        .db
        .call(move |c| {
            let ids = match search_ids(c, &p2, query.as_deref(), &envs, since, &sort, limit + 1, offset) {
                Ok(ids) => ids,
                Err(e) => return Ok(Err(e)),
            };
            let more = ids.len() as i64 > limit;
            let mut out = Vec::new();
            for id in ids.into_iter().take(limit as usize) {
                if let Some(v) = load_issue_json(c, &p2, id, &gsp)? {
                    out.push(v);
                }
            }
            Ok(Ok((out, more)))
        })
        .await??;
    let base = format!("{}/api/0/projects/{org}/{slug}/issues/?", super::base_url(&app, &headers));
    let mut resp = Json(Value::Array(items)).into_response();
    if let Ok(v) = HeaderValue::from_str(&link_header(&base, offset, limit, more)) {
        resp.headers_mut().insert(header::LINK, v);
    }
    Ok(resp)
}

/// Finds an issue of the organization by numeric id or short id (`PROJ-1A`).
pub(crate) async fn find_issue(app: &AppState, caller: &Caller, org: &str, issue: &str) -> Result<(ProjectRow, i64), ApiError> {
    caller.check_org(org)?;
    let (o, i) = (org.to_string(), issue.to_string());
    app.db
        .call(move |c| {
            let found: Option<(i64, i64)> = if let Ok(id) = i.parse::<i64>() {
                c.query_row(
                    "SELECT i.id, i.project_id FROM issues i JOIN projects p ON p.id = i.project_id JOIN organizations o ON o.id = p.org_id WHERE i.id = ? AND o.slug = ?",
                    params![id, o],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
            } else if let Some((slug, n)) = parse_short_id(&i) {
                c.query_row(
                    "SELECT i.id, i.project_id FROM issues i JOIN projects p ON p.id = i.project_id JOIN organizations o ON o.id = p.org_id WHERE p.slug = ? AND i.short_id = ? AND o.slug = ?",
                    params![slug, n, o],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
            } else {
                None
            };
            let Some((id, pid)) = found else { return Ok(None) };
            // A merged issue answers as the one it was merged into.
            let mut id = id;
            for _ in 0..16 {
                match c.query_row("SELECT merged_into FROM issues WHERE id = ?", [id], |r| r.get::<_, Option<i64>>(0))? {
                    Some(m) => id = m,
                    None => break,
                }
            }
            Ok(crate::db::project_by_id(c, pid)?.map(|p| (p, id)))
        })
        .await?
        .ok_or_else(|| ApiError::not_found("The requested resource does not exist"))
}

async fn issue_detail(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (p, id) = find_issue(&app, &caller, &org, &issue).await?;
    let v = app
        .db
        .call(move |c| {
            let mut v = load_issue_json(c, &p, id, "24h")?.expect("exists");
            v["stats"]["30d"] = issue_stats(c, id, "14d")?;
            let mut st = c.prepare(
                "SELECT a.id, a.type, a.data, a.user_id, a.created_at, u.name, u.email FROM issue_activity a LEFT JOIN users u ON u.id = a.user_id
                 WHERE a.issue_id = ? ORDER BY a.created_at DESC, a.id DESC LIMIT 100",
            )?;
            let mut act = st
                .query_map([id], |r| {
                    let user = match r.get::<_, Option<i64>>(3)? {
                        Some(uid) => json!({"id": uid.to_string(), "name": r.get::<_, Option<String>>(5)?, "email": r.get::<_, Option<String>>(6)?}),
                        None => Value::Null,
                    };
                    Ok(json!({"id": r.get::<_, i64>(0)?.to_string(), "type": r.get::<_, String>(1)?,
                              "data": serde_json::from_str::<Value>(&r.get::<_, String>(2)?).unwrap_or(Value::Null),
                              "user": user, "dateCreated": iso(r.get(4)?)}))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            // As Sentry's activity list ends with a synthetic "first seen" entry at the issue's
            // first event (src/sentry/models/activity.py, get_activities_for_group).
            act.push(json!({"id": "0", "type": "first_seen", "data": {}, "user": null, "dateCreated": v["firstSeen"]}));
            v["activity"] = Value::Array(act);
            v["userReportCount"] = json!(c.query_row("SELECT COUNT(*) FROM feedback WHERE issue_id = ?", [id], |r| r.get::<_, i64>(0))?);
            v["tags"] = tags_summary(c, id, 5)?;
            let latest: Option<String> = c.query_row("SELECT event_id FROM events WHERE issue_id = ? ORDER BY timestamp DESC LIMIT 1", [id], |r| r.get(0)).optional()?;
            v["latestEventId"] = json!(latest);
            Ok(v)
        })
        .await?;
    Ok(Json(v))
}

fn tags_summary(c: &Connection, issue_id: i64, top: i64) -> rusqlite::Result<Value> {
    let mut st = c.prepare("SELECT key, COUNT(*), SUM(times_seen) FROM issue_tags WHERE issue_id = ? GROUP BY key ORDER BY key")?;
    let keys: Vec<(String, i64, i64)> = st.query_map([issue_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for (key, n, total) in keys {
        let mut st = c.prepare_cached("SELECT value, times_seen, first_seen, last_seen FROM issue_tags WHERE issue_id = ? AND key = ? ORDER BY times_seen DESC LIMIT ?")?;
        let top_values = st
            .query_map(params![issue_id, key, top], |r| {
                Ok(json!({"key": key, "value": r.get::<_, String>(0)?, "name": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)?,
                          "firstSeen": iso(r.get(2)?), "lastSeen": iso(r.get(3)?)}))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        out.push(json!({"key": key, "name": key, "uniqueValues": n, "totalValues": total, "topValues": top_values}));
    }
    Ok(Value::Array(out))
}

/// The changes a `PUT` on issues may carry.
#[derive(Debug)]
pub enum Change {
    Status { status: String, details: Value, substatus: Option<String> },
    Merge,
    /// `assignedTo`: `user:<id>`, a user id, an email or a name; empty or null unassigns.
    Assign(Option<String>),
    Priority(String),
}

fn parse_change(body: &Value) -> Result<Vec<Change>, ApiError> {
    let mut out = Vec::new();
    if body.get("merge").is_some_and(|m| m == &json!(1) || m == &json!(true) || m == &json!("1")) {
        out.push(Change::Merge);
    }
    if let Some(s) = body.get("status").and_then(Value::as_str) {
        out.push(Change::Status {
            status: s.to_string(),
            details: body.get("statusDetails").cloned().unwrap_or(json!({})),
            substatus: body.get("substatus").and_then(Value::as_str).map(str::to_string),
        });
    }
    if let Some(a) = body.get("assignedTo") {
        let who = match a {
            Value::Null => None,
            Value::String(s) if s.trim().is_empty() => None,
            Value::String(s) => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => return Err(ApiError::bad_request("assignedTo must be a string")),
        };
        out.push(Change::Assign(who));
    }
    if let Some(p) = body.get("priority") {
        match p.as_str() {
            Some(v @ ("high" | "medium" | "low")) => out.push(Change::Priority(v.to_string())),
            _ => return Err(ApiError::bad_request("priority must be high, medium or low")),
        }
    }
    Ok(out)
}

/// `assigned:me` and `assigned_to:me` name the caller; search knows users only by id.
fn with_me(query: Option<String>, me: Option<i64>) -> Option<String> {
    let me = me.map(|id| format!("user:{id}")).unwrap_or_else(|| "none".into());
    query.map(|q| q.split_whitespace().map(|t| match t {
        "assigned:me" | "assigned_to:me" | "!assigned:me" | "!assigned_to:me" => t.replace("me", &me),
        _ => t.to_string(),
    }).collect::<Vec<_>>().join(" "))
}

/// Finds the user an `assignedTo` value names, as Sentry's Actor parsing accepts it
/// (src/sentry/api/helpers/group_index/update.py, handle_assigned_to).
fn resolve_assignee(c: &Connection, who: &str) -> Result<i64, ApiError> {
    if who.starts_with("team:") {
        return Err(ApiError::bad_request("Assigning to teams is not supported; assign a member."));
    }
    let raw = who.strip_prefix("user:").unwrap_or(who);
    let found: Option<i64> = if let Ok(id) = raw.parse::<i64>() {
        c.query_row("SELECT id FROM users WHERE id = ?", [id], |r| r.get(0)).optional()?
    } else {
        c.query_row("SELECT id FROM users WHERE lower(email) = lower(?1) OR lower(name) = lower(?1) ORDER BY id LIMIT 1", [raw], |r| r.get(0)).optional()?
    };
    found.ok_or_else(|| ApiError::bad_request(format!("No member {who}")))
}

fn apply_status(c: &Connection, p: &ProjectRow, id: i64, status: &str, details: &Value, substatus: Option<&str>, user: Option<i64>) -> Result<(), ApiError> {
    let now = now_s();
    match status {
        "resolved" | "resolvedInNextRelease" => {
            let (resolution, release): (&str, Option<String>) = if status == "resolvedInNextRelease" || details.get("inNextRelease").and_then(Value::as_bool) == Some(true) {
                // The release that is current now; any newer one must not have it.
                ("in_next_release", latest_release(c, p.id)?)
            } else if let Some(r) = details.get("inRelease").and_then(Value::as_str) {
                let r = if r == "latest" { latest_release(c, p.id)?.ok_or_else(|| ApiError::bad_request("project has no release"))? } else { r.to_string() };
                ("in_release", Some(r))
            } else {
                ("resolved", None)
            };
            // Without a release to compare with, "next release" degrades to a plain resolve.
            let resolution = if resolution != "resolved" && release.is_none() { "resolved" } else { resolution };
            c.execute(
                "UPDATE issues SET status = 'resolved', substatus = NULL, resolution = ?, resolved_in_release = ?, resolved_at = ?,
                 ignore_until = NULL, ignore_count = NULL, ignore_window = NULL, ignore_user_count = NULL, ignore_user_window = NULL WHERE id = ?",
                params![resolution, release, now, id],
            )?;
            add_activity(c, id, if resolution == "resolved" { "set_resolved" } else { "set_resolved_in_release" }, json!({"version": release, "resolution": resolution}), user)?;
        }
        "unresolved" => {
            c.execute(
                "UPDATE issues SET status = 'unresolved', substatus = 'ongoing', resolution = NULL, resolved_in_release = NULL, resolved_at = NULL,
                 ignore_until = NULL, ignore_count = NULL, ignore_window = NULL, ignore_user_count = NULL, ignore_user_window = NULL WHERE id = ?",
                [id],
            )?;
            add_activity(c, id, "set_unresolved", json!({}), user)?;
        }
        "ignored" | "archived" | "muted" => {
            let mut until = details.get("ignoreUntil").and_then(Value::as_str).and_then(super::parse_iso);
            if let Some(mins) = details.get("ignoreDuration").and_then(Value::as_i64) {
                until = Some(now + mins * 60);
            }
            let mut count = details.get("ignoreCount").and_then(Value::as_i64);
            let mut window = details.get("ignoreWindow").and_then(Value::as_i64);
            let users = details.get("ignoreUserCount").and_then(Value::as_i64);
            let user_window = details.get("ignoreUserWindow").and_then(Value::as_i64);
            if substatus == Some("archived_until_escalating") && until.is_none() && count.is_none() && users.is_none() {
                // Escalating: more than twice yesterday's volume within a day (at least 10).
                let day: i64 = c.query_row(
                    "SELECT COALESCE(SUM(events), 0) FROM issue_hourly WHERE issue_id = ? AND hour >= ?",
                    params![id, now - 86400],
                    |r| r.get(0),
                )?;
                count = Some((day * 2).max(10));
                window = Some(24 * 60);
            }
            let (times, users_seen): (i64, i64) = c.query_row("SELECT times_seen, users_seen FROM issues WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            c.execute(
                "UPDATE issues SET status = 'ignored', substatus = ?, resolution = NULL, resolved_in_release = NULL, resolved_at = NULL,
                 ignore_until = ?, ignore_count = ?, ignore_window = ?, ignore_user_count = ?, ignore_user_window = ?, ignored_at = ?,
                 ignored_times_seen = ?, ignored_users_seen = ? WHERE id = ?",
                params![
                    substatus.unwrap_or(if until.is_some() || count.is_some() || users.is_some() { "archived_until_condition_met" } else { "archived_forever" }),
                    until, count, window, users, user_window, now, times, users_seen, id
                ],
            )?;
            add_activity(c, id, "set_ignored", json!({"ignoreUntil": until, "ignoreCount": count, "ignoreWindow": window, "ignoreUserCount": users}), user)?;
        }
        other => return Err(ApiError::bad_request(format!("unknown status {other}"))),
    }
    Ok(())
}

/// Merges `ids` into the one with the most events, as Sentry picks the primary.
fn merge(c: &mut Connection, ids: &[i64], user: Option<i64>) -> Result<i64, ApiError> {
    if ids.len() < 2 {
        return Err(ApiError::bad_request("merge needs at least two issues"));
    }
    let tx = c.transaction()?;
    let mut by_count: Vec<(i64, i64)> = Vec::new();
    for id in ids {
        let n: i64 = tx.query_row("SELECT times_seen FROM issues WHERE id = ?", [id], |r| r.get(0))?;
        by_count.push((n, *id));
    }
    by_count.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let primary = by_count[0].1;
    for (_, other) in &by_count[1..] {
        tx.execute("UPDATE grouphashes SET issue_id = ? WHERE issue_id = ?", params![primary, other])?;
        tx.execute("UPDATE events SET issue_id = ? WHERE issue_id = ?", params![primary, other])?;
        tx.execute("UPDATE feedback SET issue_id = ? WHERE issue_id = ?", params![primary, other])?;
        tx.execute("INSERT INTO issue_users (issue_id, user_key, first_seen) SELECT ?, user_key, first_seen FROM issue_users WHERE issue_id = ? ON CONFLICT DO NOTHING", params![primary, other])?;
        tx.execute(
            "INSERT INTO issue_tags (issue_id, key, value, times_seen, first_seen, last_seen) SELECT ?, key, value, times_seen, first_seen, last_seen FROM issue_tags WHERE issue_id = ?
             ON CONFLICT (issue_id, key, value) DO UPDATE SET times_seen = issue_tags.times_seen + excluded.times_seen,
             first_seen = MIN(issue_tags.first_seen, excluded.first_seen), last_seen = MAX(issue_tags.last_seen, excluded.last_seen)",
            params![primary, other],
        )?;
        tx.execute(
            "INSERT INTO issue_hourly (issue_id, hour, events) SELECT ?, hour, events FROM issue_hourly WHERE issue_id = ?
             ON CONFLICT (issue_id, hour) DO UPDATE SET events = issue_hourly.events + excluded.events",
            params![primary, other],
        )?;
        tx.execute(
            "UPDATE issues SET times_seen = times_seen + (SELECT times_seen FROM issues WHERE id = ?2),
             first_seen = MIN(first_seen, (SELECT first_seen FROM issues WHERE id = ?2)), last_seen = MAX(last_seen, (SELECT last_seen FROM issues WHERE id = ?2)),
             is_crash = MAX(is_crash, (SELECT is_crash FROM issues WHERE id = ?2)) WHERE id = ?1",
            params![primary, other],
        )?;
        tx.execute("UPDATE issues SET merged_into = ? WHERE id = ?", params![primary, other])?;
        tx.execute("DELETE FROM issue_tags WHERE issue_id = ?", [other])?;
        tx.execute("DELETE FROM issue_users WHERE issue_id = ?", [other])?;
        tx.execute("DELETE FROM issue_hourly WHERE issue_id = ?", [other])?;
    }
    tx.execute("UPDATE issues SET users_seen = (SELECT COUNT(*) FROM issue_users WHERE issue_id = ?1) WHERE id = ?1", [primary])?;
    add_activity(&tx, primary, "merge", json!({"issues": by_count[1..].iter().map(|(_, i)| i.to_string()).collect::<Vec<_>>()}), user)?;
    tx.commit()?;
    Ok(primary)
}

fn apply_changes(c: &mut Connection, p: &ProjectRow, ids: &[i64], changes: &[Change], user: Option<i64>) -> Result<Value, ApiError> {
    let mut result = json!({});
    let mut ids = ids.to_vec();
    for ch in changes {
        match ch {
            Change::Merge => {
                let primary = merge(c, &ids, user)?;
                result["merge"] = json!({"parent": primary.to_string(), "children": ids.iter().filter(|i| **i != primary).map(|i| i.to_string()).collect::<Vec<_>>()});
                ids = vec![primary];
            }
            Change::Status { status, details, substatus } => {
                let tx = c.transaction()?;
                for id in &ids {
                    apply_status(&tx, p, *id, status, details, substatus.as_deref(), user)?;
                }
                tx.commit()?;
                result["status"] = json!(if status == "resolvedInNextRelease" { "resolved" } else { status.as_str() });
                result["statusDetails"] = details.clone();
            }
            Change::Assign(who) => {
                let target = match who {
                    Some(w) => Some(resolve_assignee(c, w)?),
                    None => None,
                };
                let tx = c.transaction()?;
                for id in &ids {
                    let current: Option<i64> = tx.query_row("SELECT assignee_id FROM issues WHERE id = ?", [id], |r| r.get(0))?;
                    if current == target {
                        continue;
                    }
                    tx.execute("UPDATE issues SET assignee_id = ? WHERE id = ?", params![target, id])?;
                    match target {
                        Some(uid) => {
                            let a = actor_json(&tx, Some(uid))?;
                            add_activity(&tx, *id, "assigned", json!({"assignee": uid.to_string(), "assigneeType": "user", "assigneeEmail": a["email"], "assigneeName": a["name"]}), user)?;
                        }
                        None => add_activity(&tx, *id, "unassigned", json!({}), user)?,
                    }
                }
                result["assignedTo"] = actor_json(&tx, target)?;
                tx.commit()?;
            }
            Change::Priority(pr) => {
                let tx = c.transaction()?;
                for id in &ids {
                    tx.execute("UPDATE issues SET priority = ? WHERE id = ?", params![pr, id])?;
                    add_activity(&tx, *id, "set_priority", json!({"priority": pr, "reason": "manual"}), user)?;
                }
                tx.commit()?;
                result["priority"] = json!(pr);
            }
        }
    }
    Ok(result)
}

async fn bulk_update(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
    RawQuery(raw): RawQuery,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    caller.require("event:write")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let changes = parse_change(&body)?;
    let explicit: Vec<i64> = query_values(&raw, "id").iter().filter_map(|i| i.parse().ok()).collect();
    let query = with_me(q.query.clone(), caller.token.user_id);
    let user = caller.token.user_id;
    let v = app
        .db
        .call(move |c| {
            let ids = if explicit.is_empty() {
                match search_ids(c, &p, query.as_deref(), &[], None, "date", 1000, 0) {
                    Ok(ids) => ids,
                    Err(e) => return Ok(Err(e)),
                }
            } else {
                let mut ok = Vec::new();
                for id in explicit {
                    if c.query_row("SELECT 1 FROM issues WHERE id = ? AND project_id = ?", params![id, p.id], |_| Ok(())).optional()?.is_some() {
                        ok.push(id);
                    }
                }
                ok
            };
            if ids.is_empty() {
                return Ok(Err(ApiError::not_found("no matching issues")));
            }
            Ok(apply_changes(c, &p, &ids, &changes, user))
        })
        .await??;
    Ok(Json(v))
}

async fn issue_update(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>, Json(body): Json<Value>) -> Result<Json<Value>, ApiError> {
    caller.require("event:write")?;
    let (p, id) = find_issue(&app, &caller, &org, &issue).await?;
    let changes = parse_change(&body)?;
    let user = caller.token.user_id;
    let v = app
        .db
        .call(move |c| {
            if let Err(e) = apply_changes(c, &p, &[id], &changes, user) {
                return Ok(Err(e));
            }
            Ok(Ok(load_issue_json(c, &p, id, "24h")?.expect("exists")))
        })
        .await??;
    Ok(Json(v))
}

fn delete_issues(c: &mut Connection, project_id: i64, ids: &[i64]) -> rusqlite::Result<Vec<String>> {
    let tx = c.transaction()?;
    let mut files = Vec::new();
    for id in ids {
        let mut st = tx.prepare(
            "SELECT a.path FROM attachments a JOIN events e ON e.project_id = a.project_id AND e.event_id = a.event_id WHERE e.issue_id = ?",
        )?;
        files.extend(st.query_map([id], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?);
        tx.execute(
            "DELETE FROM attachments WHERE id IN (SELECT a.id FROM attachments a JOIN events e ON e.project_id = a.project_id AND e.event_id = a.event_id WHERE e.issue_id = ?)",
            [id],
        )?;
        tx.execute("DELETE FROM events WHERE issue_id = ?", [id])?;
        for t in ["issue_tags", "issue_users", "issue_hourly"] {
            tx.execute(&format!("DELETE FROM {t} WHERE issue_id = ?"), [id])?;
        }
        tx.execute("DELETE FROM issues WHERE (id = ?1 OR merged_into = ?1) AND project_id = ?2", params![id, project_id])?;
    }
    tx.commit()?;
    Ok(files)
}

async fn issue_delete(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>) -> Result<Response, ApiError> {
    caller.require("event:admin")?;
    let (p, id) = find_issue(&app, &caller, &org, &issue).await?;
    let files = app.db.call(move |c| Ok(delete_issues(c, p.id, &[id])?)).await?;
    for f in files {
        let _ = tokio::fs::remove_file(f).await;
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn bulk_delete(State(app): State<AppState>, caller: Caller, Path((org, slug)): Path<(String, String)>, RawQuery(raw): RawQuery) -> Result<Response, ApiError> {
    caller.require("event:admin")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let ids: Vec<i64> = query_values(&raw, "id").iter().filter_map(|i| i.parse().ok()).collect();
    if ids.is_empty() {
        return Err(ApiError::bad_request("pass the issues to delete as ?id="));
    }
    let files = app.db.call(move |c| Ok(delete_issues(c, p.id, &ids)?)).await?;
    for f in files {
        let _ = tokio::fs::remove_file(f).await;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The event in Sentry's API shape: interfaces as `entries`, tags as a list.
pub fn event_api_json(p: &ProjectRow, issue_id: Option<i64>, ev: &Value, tags: &Value) -> Value {
    let mut entries = Vec::new();
    if let Some(e) = ev.get("exception") {
        entries.push(json!({"type": "exception", "data": e}));
    }
    if let Some(m) = ev.get("logentry") {
        entries.push(json!({"type": "message", "data": m}));
    } else if let Some(m) = ev.get("message").filter(|m| m.is_string()) {
        entries.push(json!({"type": "message", "data": {"formatted": m}}));
    }
    if let Some(t) = ev.get("threads") {
        entries.push(json!({"type": "threads", "data": t}));
    }
    if let Some(s) = ev.get("stacktrace") {
        entries.push(json!({"type": "stacktrace", "data": s}));
    }
    if let Some(b) = ev.get("breadcrumbs") {
        entries.push(json!({"type": "breadcrumbs", "data": b}));
    }
    if let Some(r) = ev.get("request").filter(|r| r.as_object().is_some_and(|o| !o.is_empty())) {
        entries.push(json!({"type": "request", "data": r}));
    }
    if let Some(d) = ev.get("debug_meta") {
        entries.push(json!({"type": "debugmeta", "data": d}));
    }
    let tag_list: Vec<Value> = tags
        .as_object()
        .map(|m| m.iter().map(|(k, v)| json!({"key": k, "value": v})).collect())
        .unwrap_or_default();
    let ts = ev.get("timestamp").and_then(Value::as_f64).unwrap_or(0.0);
    let received = ev.get("received").and_then(Value::as_f64).unwrap_or(ts);
    let summary = crate::process::normalize::summarize(ev);
    json!({
        "id": ev.get("event_id"),
        "eventID": ev.get("event_id"),
        "groupID": issue_id.map(|i| i.to_string()),
        "projectID": p.id.to_string(),
        "title": summary.title,
        "culprit": summary.culprit,
        "metadata": summary.metadata,
        "message": crate::grouping::message_for_grouping(ev).unwrap_or_default(),
        "platform": ev.get("platform"),
        "type": ev.get("type"),
        "level": ev.get("level"),
        "dateCreated": crate::process::normalize::iso_ms((ts * 1000.0) as i64),
        "dateReceived": crate::process::normalize::iso_ms((received * 1000.0) as i64),
        "release": ev.get("release").map(|r| json!({"version": r})),
        "environment": ev.get("environment"),
        "dist": ev.get("dist"),
        "user": ev.get("user"),
        "contexts": ev.get("contexts").cloned().unwrap_or(json!({})),
        "sdk": ev.get("sdk"),
        "tags": tag_list,
        "fingerprints": ev.get("fingerprint").cloned().unwrap_or(json!(["{{ default }}"])),
        "errors": ev.get("errors").cloned().unwrap_or(json!([])),
        "entries": entries,
        "extra": ev.get("extra").cloned().unwrap_or(json!({})),
        "modules": ev.get("modules").cloned().unwrap_or(json!({})),
    })
}

fn load_event(c: &Connection, p: &ProjectRow, where_sql: &str, arg: SqlValue) -> rusqlite::Result<Option<Value>> {
    let row: Option<(Option<i64>, String, Vec<u8>, String)> = c
        .query_row(
            &format!("SELECT issue_id, event_id, data, tags FROM events WHERE project_id = ? AND {where_sql}"),
            params![p.id, arg],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((issue_id, event_id, blob, tags)) = row else { return Ok(None) };
    let ev = unpack(&blob).map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
    let tags: Value = serde_json::from_str(&tags).unwrap_or(json!({}));
    let mut v = event_api_json(p, issue_id, &ev, &tags);
    // Neighbours within the issue, for paging through events.
    if let Some(iid) = issue_id {
        let ts: i64 = c.query_row("SELECT timestamp FROM events WHERE project_id = ? AND event_id = ?", params![p.id, event_id], |r| r.get(0))?;
        let prev: Option<String> = c
            .query_row("SELECT event_id FROM events WHERE issue_id = ? AND (timestamp, event_id) < (?, ?) ORDER BY timestamp DESC, event_id DESC LIMIT 1", params![iid, ts, event_id], |r| r.get(0))
            .optional()?;
        let next: Option<String> = c
            .query_row("SELECT event_id FROM events WHERE issue_id = ? AND (timestamp, event_id) > (?, ?) ORDER BY timestamp, event_id LIMIT 1", params![iid, ts, event_id], |r| r.get(0))
            .optional()?;
        v["previousEventID"] = json!(prev);
        v["nextEventID"] = json!(next);
    }
    let mut st = c.prepare("SELECT id, name, content_type, attachment_type, size FROM attachments WHERE project_id = ? AND event_id = ?")?;
    let atts = st
        .query_map(params![p.id, event_id], |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?.to_string(), "name": r.get::<_, String>(1)?, "mimetype": r.get::<_, Option<String>>(2)?,
                      "type": r.get::<_, String>(3)?, "size": r.get::<_, i64>(4)?}))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    v["attachments"] = Value::Array(atts);
    Ok(Some(v))
}

async fn issue_events(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, issue)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (p, id) = find_issue(&app, &caller, &org, &issue).await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let offset = q.cursor.as_deref().and_then(|c| c.split(':').nth(1)).and_then(|o| o.parse::<i64>().ok()).unwrap_or(0).max(0);
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT event_id, timestamp, title, level, release, environment, user_key, tags FROM events WHERE issue_id = ? ORDER BY timestamp DESC LIMIT ? OFFSET ?",
            )?;
            let rows = st
                .query_map(params![id, limit, offset], |r| {
                    let tags: Value = serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or(json!({}));
                    Ok(json!({
                        "id": r.get::<_, String>(0)?, "eventID": r.get::<_, String>(0)?, "groupID": id.to_string(), "projectID": p.id.to_string(),
                        "dateCreated": crate::process::normalize::iso_ms(r.get(1)?), "title": r.get::<_, String>(2)?,
                        "level": r.get::<_, String>(3)?, "release": r.get::<_, Option<String>>(4)?, "environment": r.get::<_, Option<String>>(5)?,
                        "user": r.get::<_, Option<String>>(6)?,
                        "tags": tags.as_object().map(|m| m.iter().map(|(k, v)| json!({"key": k, "value": v})).collect::<Vec<_>>()).unwrap_or_default(),
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn issue_event(State(app): State<AppState>, caller: Caller, Path((org, issue, event)): Path<(String, String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (p, id) = find_issue(&app, &caller, &org, &issue).await?;
    let v = app
        .db
        .call(move |c| {
            let (sql, arg): (&str, SqlValue) = match event.as_str() {
                "latest" | "recommended" => ("event_id = (SELECT event_id FROM events WHERE issue_id = ? ORDER BY timestamp DESC LIMIT 1)", id.into()),
                "oldest" => ("event_id = (SELECT event_id FROM events WHERE issue_id = ? ORDER BY timestamp ASC LIMIT 1)", id.into()),
                e => ("event_id = ?", e.replace('-', "").into()),
            };
            Ok(load_event(c, &p, sql, arg)?)
        })
        .await?
        .ok_or_else(|| ApiError::not_found("Event not found"))?;
    Ok(Json(v))
}

async fn project_event(State(app): State<AppState>, caller: Caller, Path((org, slug, event)): Path<(String, String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let v = app
        .db
        .call(move |c| Ok(load_event(c, &p, "event_id = ?", event.replace('-', "").into())?))
        .await?
        .ok_or_else(|| ApiError::not_found("Event not found"))?;
    Ok(Json(v))
}

/// The project's tag keys with how many distinct values and events they have
/// (Sentry's project tags endpoint, for search autocomplete).
async fn project_tags(State(app): State<AppState>, caller: Caller, Path((org, slug)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let pid = p.id;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT t.key, COUNT(DISTINCT t.value), SUM(t.times_seen) FROM issue_tags t JOIN issues i ON i.id = t.issue_id
                 WHERE i.project_id = ? AND i.merged_into IS NULL GROUP BY t.key ORDER BY SUM(t.times_seen) DESC LIMIT 200",
            )?;
            let rows = st
                .query_map([pid], |r| {
                    let key: String = r.get(0)?;
                    Ok(json!({"key": key, "name": key, "uniqueValues": r.get::<_, i64>(1)?, "totalValues": r.get::<_, i64>(2)?}))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

#[derive(Deserialize)]
struct TagValuesQuery {
    query: Option<String>,
}

/// Values of one tag across the project, most seen first; `?query=` filters by substring.
async fn project_tag_values(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug, key)): Path<(String, String, String)>,
    Query(q): Query<TagValuesQuery>,
) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let pid = p.id;
    let needle = q.query.unwrap_or_default().to_lowercase();
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT t.value, SUM(t.times_seen), MIN(t.first_seen), MAX(t.last_seen) FROM issue_tags t JOIN issues i ON i.id = t.issue_id
                 WHERE i.project_id = ? AND i.merged_into IS NULL AND t.key = ? AND (? = '' OR instr(lower(t.value), ?) > 0)
                 GROUP BY t.value ORDER BY SUM(t.times_seen) DESC LIMIT 100",
            )?;
            let rows = st
                .query_map(params![pid, key, needle, needle], |r| {
                    let value: String = r.get(0)?;
                    Ok(json!({"key": key, "value": value, "name": value, "count": r.get::<_, i64>(1)?, "firstSeen": iso(r.get(2)?), "lastSeen": iso(r.get(3)?)}))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn issue_tags(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    Ok(Json(app.db.call(move |c| Ok(tags_summary(c, id, 9)?)).await?))
}

async fn issue_tag_values(State(app): State<AppState>, caller: Caller, Path((org, issue, key)): Path<(String, String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare("SELECT value, times_seen, first_seen, last_seen FROM issue_tags WHERE issue_id = ? AND key = ? ORDER BY times_seen DESC LIMIT 1000")?;
            let rows = st
                .query_map(params![id, key], |r| {
                    Ok(json!({"key": key, "value": r.get::<_, String>(0)?, "name": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)?,
                              "firstSeen": iso(r.get(2)?), "lastSeen": iso(r.get(3)?)}))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

fn feedback_rows(c: &Connection, p: &ProjectRow, where_sql: &str, arg: i64) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare(&format!(
        "SELECT f.id, f.feedback_id, f.associated_event_id, f.name, f.email, f.message, f.url, f.created_at, f.issue_id, i.short_id, i.title
         FROM feedback f LEFT JOIN issues i ON i.id = f.issue_id WHERE {where_sql} ORDER BY f.created_at DESC LIMIT 500"
    ))?;
    st.query_map([arg], |r| {
        let issue = match r.get::<_, Option<i64>>(8)? {
            Some(iid) => json!({"id": iid.to_string(), "shortId": short_id(&p.slug, r.get::<_, i64>(9)?), "title": r.get::<_, String>(10)?}),
            None => Value::Null,
        };
        Ok(json!({
            "id": r.get::<_, i64>(0)?.to_string(), "feedbackID": r.get::<_, String>(1)?, "eventID": r.get::<_, Option<String>>(2)?,
            "name": r.get::<_, Option<String>>(3)?, "email": r.get::<_, Option<String>>(4)?, "comments": r.get::<_, String>(5)?,
            "url": r.get::<_, Option<String>>(6)?, "dateCreated": iso(r.get(7)?), "issue": issue,
        }))
    })?
    .collect()
}

async fn issue_feedback(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (p, id) = find_issue(&app, &caller, &org, &issue).await?;
    Ok(Json(Value::Array(app.db.call(move |c| Ok(feedback_rows(c, &p, "f.issue_id = ?", id)?)).await?)))
}

async fn project_feedback(State(app): State<AppState>, caller: Caller, Path((org, slug)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let pid = p.id;
    Ok(Json(Value::Array(app.db.call(move |c| Ok(feedback_rows(c, &p, "f.project_id = ?", pid)?)).await?)))
}

async fn event_attachments(State(app): State<AppState>, caller: Caller, Path((org, slug, event)): Path<(String, String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let eid = event.replace('-', "");
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare("SELECT id, name, content_type, attachment_type, size, sha1, created_at FROM attachments WHERE project_id = ? AND event_id = ? ORDER BY id")?;
            let rows = st
                .query_map(params![p.id, eid], |r| {
                    Ok(json!({"id": r.get::<_, i64>(0)?.to_string(), "name": r.get::<_, String>(1)?, "mimetype": r.get::<_, Option<String>>(2)?,
                              "type": r.get::<_, String>(3)?, "size": r.get::<_, i64>(4)?, "sha1": r.get::<_, String>(5)?, "dateCreated": iso(r.get(6)?)}))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

/// Downloads one attachment. Minidumps hold pieces of a player's memory: they need
/// `event:admin`.
async fn attachment_download(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug, event, id)): Path<(String, String, String, i64)>,
) -> Result<Response, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let eid = event.replace('-', "");
    let row: Option<(String, Option<String>, String, String)> = app
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT name, content_type, attachment_type, path FROM attachments WHERE id = ? AND project_id = ? AND event_id = ?",
                params![id, p.id, eid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?)
        })
        .await?;
    let (name, ct, ty, path) = row.ok_or_else(|| ApiError::not_found("attachment not found"))?;
    if ty == "event.minidump" {
        caller.require("event:admin")?;
    }
    let data = tokio::fs::read(&path).await.map_err(|_| ApiError::not_found("attachment file is gone (retention)"))?;
    let safe: String = name.chars().filter(|c| !c.is_control() && *c != '"').collect();
    let mut resp = Response::new(Body::from(data));
    resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(ct.as_deref().unwrap_or("application/octet-stream")).unwrap_or(HeaderValue::from_static("application/octet-stream")));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{safe}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

/// Accepted, rate-limited and client-discarded events per hour (Sentry's outcomes, simplified).
async fn project_stats(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    caller.require("project:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let since = now_s() - super::releases::period_ms(q.stats_period.as_deref(), 86_400_000) / 1000;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT hour, category, outcome, reason, SUM(quantity) FROM outcomes WHERE project_id = ? AND hour >= ? GROUP BY hour, category, outcome, reason ORDER BY hour",
            )?;
            let rows = st
                .query_map(params![p.id, since / 3600 * 3600], |r| {
                    Ok(json!({"timestamp": iso(r.get(0)?), "category": r.get::<_, String>(1)?, "outcome": r.get::<_, String>(2)?,
                              "reason": r.get::<_, String>(3)?, "quantity": r.get::<_, i64>(4)?}))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn project_environments(State(app): State<AppState>, caller: Caller, Path((org, slug)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("project:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT DISTINCT environment FROM events WHERE project_id = ?1 AND environment IS NOT NULL
                 UNION SELECT DISTINCT environment FROM app_sessions WHERE project_id = ?1 ORDER BY 1",
            )?;
            let rows = st.query_map([p.id], |r| Ok(json!({"name": r.get::<_, String>(0)?})))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

/// Latest events of a project (newest first), optionally for one environment.
async fn project_events(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let offset = q.cursor.as_deref().and_then(|c| c.split(':').nth(1)).and_then(|o| o.parse::<i64>().ok()).unwrap_or(0).max(0);
    let env = query_values(&raw, "environment").into_iter().next();
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT e.event_id, e.timestamp, e.title, e.level, e.release, e.environment, e.issue_id, i.short_id FROM events e
                 LEFT JOIN issues i ON i.id = e.issue_id WHERE e.project_id = ? AND (? IS NULL OR e.environment = ?)
                 ORDER BY e.timestamp DESC LIMIT ? OFFSET ?",
            )?;
            let rows = st
                .query_map(params![p.id, env, env, limit, offset], |r| {
                    Ok(json!({
                        "eventID": r.get::<_, String>(0)?, "dateCreated": crate::process::normalize::iso_ms(r.get(1)?),
                        "title": r.get::<_, String>(2)?, "level": r.get::<_, String>(3)?, "release": r.get::<_, Option<String>>(4)?,
                        "environment": r.get::<_, Option<String>>(5)?, "groupID": r.get::<_, Option<i64>>(6)?.map(|i| i.to_string()),
                        "shortId": r.get::<_, Option<i64>>(7)?.map(|n| short_id(&p.slug, n)),
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

/// What a project's front page needs in one call: events and crashes over time, new issues,
/// regressions, users affected, open issues, and the health of the latest releases.
async fn project_overview(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let period = q.stats_period.clone().unwrap_or_else(|| "24h".into());
    let period_s = super::releases::period_ms(Some(&period), 86_400_000) / 1000;
    let env = query_values(&raw, "environment").into_iter().next();
    let v = app
        .db
        .call(move |c| {
            let now = now_s();
            let since = now - period_s;
            let bucket = if period_s > 2 * 86400 { 86400 } else { 3600 };
            let start = since / bucket * bucket;
            let n = ((now / bucket * bucket - start) / bucket + 1) as usize;
            let series = |crash_only: bool| -> rusqlite::Result<Value> {
                let mut counts = vec![0i64; n];
                let mut st = c.prepare_cached(
                    "SELECT e.timestamp / 1000, i.is_crash FROM events e JOIN issues i ON i.id = e.issue_id
                     WHERE e.project_id = ? AND e.timestamp >= ? * 1000 AND (? IS NULL OR e.environment = ?)",
                )?;
                let rows = st.query_map(params![p.id, start, env, env], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
                for row in rows {
                    let (ts, crash) = row?;
                    if crash_only && crash == 0 {
                        continue;
                    }
                    let idx = ((ts - start) / bucket) as usize;
                    if idx < n {
                        counts[idx] += 1;
                    }
                }
                Ok(Value::Array(counts.iter().enumerate().map(|(i, c)| json!([start + i as i64 * bucket, c])).collect()))
            };
            let events = series(false)?;
            let crashes = series(true)?;
            let scalar = |sql: &str| -> rusqlite::Result<i64> { c.query_row(sql, params![p.id, since], |r| r.get(0)) };
            let new_issues = scalar("SELECT COUNT(*) FROM issues WHERE project_id = ? AND first_seen >= ? AND merged_into IS NULL")?;
            let regressions = scalar(
                "SELECT COUNT(*) FROM issue_activity a JOIN issues i ON i.id = a.issue_id WHERE i.project_id = ? AND a.type = 'set_regression' AND a.created_at >= ?",
            )?;
            let users: i64 = c.query_row(
                "SELECT COUNT(DISTINCT user_key) FROM events WHERE project_id = ? AND timestamp >= ? * 1000 AND (? IS NULL OR environment = ?)",
                params![p.id, since, env, env],
                |r| r.get(0),
            )?;
            let unresolved: i64 = c.query_row(
                "SELECT COUNT(*) FROM issues WHERE project_id = ? AND status = 'unresolved' AND merged_into IS NULL",
                [p.id],
                |r| r.get(0),
            )?;
            let mut st = c.prepare(
                "SELECT r.version FROM releases r JOIN release_projects rp ON rp.release_id = r.id WHERE rp.project_id = ? ORDER BY r.date_created DESC, r.id DESC LIMIT 5",
            )?;
            let versions = st.query_map([p.id], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
            let mut releases = Vec::new();
            for v in versions {
                let h = crate::process::sessions::release_health(c, p.id, &v, env.as_deref(), since * 1000)?;
                releases.push(json!({"version": v, "health": h}));
            }
            Ok(json!({
                "statsPeriod": period, "environment": env, "events": events, "crashes": crashes,
                "newIssues": new_issues, "regressions": regressions, "usersAffected": users, "unresolvedIssues": unresolved,
                "releases": releases,
            }))
        })
        .await?;
    Ok(Json(v))
}

/// Used by release resolution checks elsewhere.
pub fn compare_releases(c: &Connection, org_id: i64, a: &str, b: &str) -> rusqlite::Result<std::cmp::Ordering> {
    release_cmp(c, org_id, a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::iso_opt;

    #[test]
    fn link_header_shape() {
        let h = link_header("http://x/api/0/projects/o/p/issues/?", 25, 25, true);
        assert!(h.contains("rel=\"next\"; results=\"true\"; cursor=\"0:50:0\""));
        assert!(h.contains("rel=\"previous\"; results=\"true\"; cursor=\"0:0:1\""));
    }

    #[test]
    fn raw_query_values() {
        let raw = Some("environment=demo&environment=play%20test&id=3".to_string());
        assert_eq!(query_values(&raw, "environment"), vec!["demo", "play test"]);
        assert_eq!(query_values(&raw, "id"), vec!["3"]);
    }

    #[test]
    fn iso_null() {
        assert_eq!(iso_opt(None), Value::Null);
    }
}

// ---- Comments (Sentry's group notes: src/sentry/issues/endpoints/group_notes.py) ---------------

fn note_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let data = serde_json::from_str::<Value>(&r.get::<_, String>(1)?).unwrap_or(json!({}));
    let user = match r.get::<_, Option<i64>>(3)? {
        Some(uid) => json!({"id": uid.to_string(), "name": r.get::<_, Option<String>>(4)?, "email": r.get::<_, Option<String>>(5)?}),
        None => Value::Null,
    };
    Ok(json!({"id": r.get::<_, i64>(0)?.to_string(), "type": "note", "data": {"text": data["text"]}, "user": user, "dateCreated": iso(r.get(2)?)}))
}

const NOTE_COLS: &str = "a.id, a.data, a.created_at, a.user_id, u.name, u.email FROM issue_activity a LEFT JOIN users u ON u.id = a.user_id";

async fn list_notes(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare(&format!("SELECT {NOTE_COLS} WHERE a.issue_id = ? AND a.type = 'note' ORDER BY a.created_at DESC, a.id DESC"))?;
            Ok(st.query_map([id], note_json)?.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

fn note_text(body: &Value) -> Result<String, ApiError> {
    let text = body.get("text").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if text.is_empty() {
        return Err(ApiError::bad_request("text: This field is required."));
    }
    if text.chars().count() > 10_000 {
        return Err(ApiError::bad_request("text: at most 10000 characters"));
    }
    Ok(text.to_string())
}

async fn create_note(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>, Json(body): Json<Value>) -> Result<Response, ApiError> {
    caller.require("event:read")?;
    let user = caller.token.user_id.ok_or_else(|| ApiError::forbidden("comments need a user; organization tokens cannot post them"))?;
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    let text = note_text(&body)?;
    let v = app
        .db
        .call(move |c| {
            // Sentry refuses an identical comment from the same person ("You have already posted
            // that comment."); a repeated click must not post twice.
            let dup: Option<i64> = c
                .query_row(
                    "SELECT 1 FROM issue_activity WHERE issue_id = ? AND type = 'note' AND user_id = ? AND json_extract(data, '$.text') = ? LIMIT 1",
                    params![id, user, text],
                    |r| r.get(0),
                )
                .optional()?;
            if dup.is_some() {
                return Ok(Err(ApiError::bad_request("You have already posted that comment.")));
            }
            add_activity(c, id, "note", json!({"text": text}), Some(user))?;
            let nid = c.last_insert_rowid();
            Ok(Ok(c.query_row(&format!("SELECT {NOTE_COLS} WHERE a.id = ?"), [nid], note_json)?))
        })
        .await??;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

/// A comment may be changed or removed by its author; admins may remove any.
async fn note_owner_check(app: &AppState, caller: &Caller, issue_id: i64, note: i64, deleting: bool) -> Result<(), ApiError> {
    let owner: Option<Option<i64>> = app
        .db
        .call(move |c| Ok(c.query_row("SELECT user_id FROM issue_activity WHERE id = ? AND issue_id = ? AND type = 'note'", params![note, issue_id], |r| r.get(0)).optional()?))
        .await?;
    let Some(owner) = owner else { return Err(ApiError::not_found("comment not found")) };
    let admin = caller.token.has_scope("event:admin") || caller.token.has_scope("org:admin");
    if owner == caller.token.user_id || (deleting && admin) {
        Ok(())
    } else {
        Err(ApiError::forbidden("only the author can change this comment"))
    }
}

async fn update_note(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, issue, note)): Path<(String, String, i64)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    note_owner_check(&app, &caller, id, note, false).await?;
    let text = note_text(&body)?;
    let v = app
        .db
        .call(move |c| {
            c.execute("UPDATE issue_activity SET data = ? WHERE id = ?", params![json!({"text": text}).to_string(), note])?;
            Ok(c.query_row(&format!("SELECT {NOTE_COLS} WHERE a.id = ?"), [note], note_json)?)
        })
        .await?;
    Ok(Json(v))
}

async fn delete_note(State(app): State<AppState>, caller: Caller, Path((org, issue, note)): Path<(String, String, i64)>) -> Result<Response, ApiError> {
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    note_owner_check(&app, &caller, id, note, true).await?;
    app.db.call(move |c| Ok(c.execute("DELETE FROM issue_activity WHERE id = ?", [note])?)).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---- External links (tickets in GitHub, Jira, Linear...; shown as Sentry's `annotations`) -------

/// "GitHub #123", "Jira GAME-42", or the host for anything else.
pub fn link_label(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split('/').next().unwrap_or("").to_ascii_lowercase();
    let path: Vec<&str> = rest.split(['/', '?', '#']).skip(1).filter(|s| !s.is_empty()).collect();
    if host.ends_with("github.com") && path.len() >= 4 && matches!(path[2], "issues" | "pull") {
        return format!("GitHub {}/{}#{}", path[0], path[1], path[3]);
    }
    if host.ends_with("gitlab.com") {
        if let Some(i) = path.iter().position(|p| *p == "issues" || *p == "merge_requests") {
            if let Some(n) = path.get(i + 1) {
                return format!("GitLab #{n}");
            }
        }
    }
    if host.ends_with("atlassian.net") || path.first() == Some(&"browse") {
        if let Some(key) = path.iter().rev().find(|p| p.contains('-') && p.chars().any(|c| c.is_ascii_digit()) && p.chars().next().is_some_and(|c| c.is_ascii_uppercase())) {
            return format!("Jira {key}");
        }
    }
    if host == "linear.app" && path.len() >= 3 && path[1] == "issue" {
        return format!("Linear {}", path[2]);
    }
    host
}

fn link_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let url: String = r.get(1)?;
    Ok(json!({"id": r.get::<_, i64>(0)?.to_string(), "url": url, "displayName": r.get::<_, Option<String>>(2)?.unwrap_or_else(|| link_label(&url)), "dateCreated": iso(r.get(3)?)}))
}

async fn list_links(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    let v = app
        .db
        .call(move |c| {
            let mut st = c.prepare("SELECT id, url, title, created_at FROM issue_links WHERE issue_id = ? ORDER BY id")?;
            Ok(st.query_map([id], link_json)?.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

async fn create_link(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>, Json(body): Json<Value>) -> Result<Response, ApiError> {
    caller.require("event:write")?;
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    let url = body.get("url").and_then(Value::as_str).map(str::trim).unwrap_or("").to_string();
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 2000 || url.contains(char::is_whitespace) {
        return Err(ApiError::bad_request("url must be an http(s) link"));
    }
    let title = body.get("title").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(|t| t.chars().take(200).collect::<String>());
    let user = caller.token.user_id;
    let v = app
        .db
        .call(move |c| {
            let n = c.execute(
                "INSERT OR IGNORE INTO issue_links (issue_id, url, title, user_id, created_at) VALUES (?, ?, ?, ?, ?)",
                params![id, url, title, user, now_s()],
            )?;
            if n == 1 {
                // Sentry's CREATE_ISSUE activity: an external issue was linked.
                add_activity(c, id, "create_issue", json!({"location": url, "title": title.clone().unwrap_or_else(|| link_label(&url))}), user)?;
            }
            Ok(c.query_row("SELECT id, url, title, created_at FROM issue_links WHERE issue_id = ? AND url = ?", params![id, url], link_json)?)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

async fn delete_link(State(app): State<AppState>, caller: Caller, Path((org, issue, link)): Path<(String, String, i64)>) -> Result<Response, ApiError> {
    caller.require("event:write")?;
    let (_, id) = find_issue(&app, &caller, &org, &issue).await?;
    let n = app.db.call(move |c| Ok(c.execute("DELETE FROM issue_links WHERE id = ? AND issue_id = ?", params![link, id])?)).await?;
    if n == 0 {
        return Err(ApiError::not_found("link not found"));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
