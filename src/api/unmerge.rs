//! An issue's grouping hashes and unmerge, as Sentry does it
//! (src/sentry/issues/endpoints/group_hashes.py, src/sentry/tasks/unmerge.py):
//! `GET .../issues/{id}/hashes/` lists the hashes the issue's events arrived with, newest first,
//! with each hash's latest event; `PUT .../issues/{id}/hashes/?id=<hash>&id=<hash>` moves the
//! events of those hashes into one new issue. Both issues' counts, players, tags and hourly
//! counts are then rebuilt from their events, and each gets an `unmerge_source` /
//! `unmerge_destination` activity (src/sentry/types/activity.py).

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{Connection, params, params_from_iter};
use serde_json::{Value, json};

use crate::db::unpack;
use crate::grouping::Grouper;
use crate::process::issues::add_activity;
use crate::process::normalize::{is_crash, summarize};
use crate::server::{ApiError, AppState};

use super::issues::find_issue;
use super::search::short_id;
use super::{Caller, iso};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/organizations/{org}/issues/{issue}/hashes/", get(list).put(unmerge))
}

/// Events stored before their hash was recorded get it from the grouper now, on the event as it
/// was stored (already classified), which is how it was grouped then.
fn backfill(c: &Connection, grouper: &Grouper, issue: i64) -> anyhow::Result<()> {
    let rows: Vec<(i64, Vec<u8>)> = {
        let mut st = c.prepare("SELECT id, data FROM events WHERE issue_id = ? AND primary_hash IS NULL")?;
        st.query_map([issue], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, data) in rows {
        let event = unpack(&data)?;
        if let Some(h) = grouper.group(&event).hashes.first() {
            c.execute("UPDATE events SET primary_hash = ? WHERE id = ?", params![h, id])?;
        }
    }
    Ok(())
}

async fn list(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let (project, id) = find_issue(&app, &caller, &org, &issue).await?;
    let grouper = app.processor.grouper.for_project(&project.settings);
    let v = app
        .db
        .call(move |c| {
            backfill(c, &grouper, id)?;
            let mut st = c.prepare(
                "SELECT primary_hash, COUNT(*), MAX(timestamp),
                        (SELECT x.event_id FROM events x WHERE x.issue_id = e.issue_id AND x.primary_hash = e.primary_hash ORDER BY x.timestamp DESC, x.id DESC LIMIT 1),
                        (SELECT x.title FROM events x WHERE x.issue_id = e.issue_id AND x.primary_hash = e.primary_hash ORDER BY x.timestamp DESC, x.id DESC LIMIT 1),
                        (SELECT x.culprit FROM events x WHERE x.issue_id = e.issue_id AND x.primary_hash = e.primary_hash ORDER BY x.timestamp DESC, x.id DESC LIMIT 1)
                 FROM events e WHERE e.issue_id = ? AND e.primary_hash IS NOT NULL GROUP BY primary_hash ORDER BY MAX(timestamp) DESC",
            )?;
            let rows = st
                .query_map([id], |r| {
                    let ts: i64 = r.get(2)?;
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "count": r.get::<_, i64>(1)?,
                        "latestEvent": {
                            "eventID": r.get::<_, String>(3)?,
                            "title": r.get::<_, String>(4)?,
                            "culprit": r.get::<_, Option<String>>(5)?,
                            "dateCreated": iso(ts / 1000),
                        },
                        "mergedBySeer": false,
                        "seerMatchDistance": null,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(v)))
}

/// Rebuilds what an issue counts from the events it holds (Sentry's unmerge repairs
/// denormalizations the same way).
fn rebuild(c: &Connection, issue: i64) -> rusqlite::Result<()> {
    c.execute("DELETE FROM issue_tags WHERE issue_id = ?", [issue])?;
    c.execute(
        "INSERT INTO issue_tags (issue_id, key, value, times_seen, first_seen, last_seen)
         SELECT ?1, t.key, t.value, COUNT(*), MIN(e.timestamp / 1000), MAX(e.timestamp / 1000)
         FROM events e, json_each(e.tags) t WHERE e.issue_id = ?1 GROUP BY t.key, t.value",
        [issue],
    )?;
    c.execute("DELETE FROM issue_hourly WHERE issue_id = ?", [issue])?;
    c.execute(
        "INSERT INTO issue_hourly (issue_id, hour, events) SELECT ?1, timestamp / 1000 / 3600 * 3600, COUNT(*) FROM events WHERE issue_id = ?1 GROUP BY 2",
        [issue],
    )?;
    c.execute("DELETE FROM issue_users WHERE issue_id = ?", [issue])?;
    c.execute(
        "INSERT INTO issue_users (issue_id, user_key, first_seen) SELECT ?1, user_key, MIN(timestamp / 1000) FROM events WHERE issue_id = ?1 AND user_key IS NOT NULL GROUP BY user_key",
        [issue],
    )?;
    c.execute(
        "UPDATE issues SET
            times_seen = (SELECT COUNT(*) FROM events WHERE issue_id = ?1),
            users_seen = (SELECT COUNT(*) FROM issue_users WHERE issue_id = ?1),
            first_seen = COALESCE((SELECT MIN(timestamp) / 1000 FROM events WHERE issue_id = ?1), first_seen),
            last_seen = COALESCE((SELECT MAX(timestamp) / 1000 FROM events WHERE issue_id = ?1), last_seen),
            first_release = (SELECT release FROM events WHERE issue_id = ?1 AND release IS NOT NULL ORDER BY timestamp, id LIMIT 1),
            last_release = (SELECT release FROM events WHERE issue_id = ?1 AND release IS NOT NULL ORDER BY timestamp DESC, id DESC LIMIT 1)
         WHERE id = ?1",
        [issue],
    )?;
    Ok(())
}

async fn unmerge(State(app): State<AppState>, caller: Caller, Path((org, issue)): Path<(String, String)>, RawQuery(q): RawQuery) -> Result<Response, ApiError> {
    caller.require("event:write")?;
    let (project, id) = find_issue(&app, &caller, &org, &issue).await?;
    let mut hashes = super::issues::query_values(&q, "id");
    hashes.sort();
    hashes.dedup();
    if hashes.is_empty() {
        return Ok(StatusCode::OK.into_response());
    }
    let grouper = app.processor.grouper.for_project(&project.settings);
    let user = caller.token.user_id;
    let slug = project.slug.clone();
    let out = app
        .db
        .call(move |c| {
            backfill(c, &grouper, id)?;
            let tx = c.transaction()?;
            let marks = vec!["?"; hashes.len()].join(",");
            let mut args: Vec<rusqlite::types::Value> = vec![id.into()];
            args.extend(hashes.iter().map(|h| h.clone().into()));
            let moving: i64 = tx.query_row(&format!("SELECT COUNT(*) FROM events WHERE issue_id = ? AND primary_hash IN ({marks})"), params_from_iter(args.iter()), |r| r.get(0))?;
            let total: i64 = tx.query_row("SELECT COUNT(*) FROM events WHERE issue_id = ?", [id], |r| r.get(0))?;
            if moving == 0 {
                return Ok(Err(ApiError::bad_request("none of these hashes has events in this issue")));
            }
            if moving == total {
                return Ok(Err(ApiError::bad_request("unmerging every hash would leave the issue empty; keep at least one")));
            }
            // The new issue looks like its newest event.
            let (latest, project_id): (Vec<u8>, i64) = tx.query_row(
                &format!("SELECT data, project_id FROM events WHERE issue_id = ? AND primary_hash IN ({marks}) ORDER BY timestamp DESC, id DESC LIMIT 1"),
                params_from_iter(args.iter()),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let event = unpack(&latest)?;
            let summary = summarize(&event);
            let grouping = grouper.group(&event);
            let short: i64 = tx.query_row("UPDATE projects SET next_short_id = next_short_id + 1 WHERE id = ? RETURNING next_short_id - 1", [project_id], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO issues (project_id, short_id, title, culprit, level, type, platform, metadata, status, substatus, first_seen, last_seen, is_crash, grouping)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'unresolved', 'new', 0, 0, ?, ?)",
                params![
                    project_id,
                    short,
                    summary.title,
                    summary.culprit,
                    event.get("level").and_then(Value::as_str).unwrap_or("error"),
                    event.get("type").and_then(Value::as_str).unwrap_or("error"),
                    event.get("platform").and_then(Value::as_str),
                    summary.metadata.to_string(),
                    is_crash(&event) as i64,
                    json!({"variant": grouping.variant, "components": grouping.components}).to_string(),
                ],
            )?;
            let new_id = tx.last_insert_rowid();
            let mut moved_args: Vec<rusqlite::types::Value> = vec![new_id.into(), id.into()];
            moved_args.extend(hashes.iter().map(|h| h.clone().into()));
            // Future events with these hashes go to the new issue.
            tx.execute(&format!("UPDATE grouphashes SET issue_id = ? WHERE issue_id = ? AND hash IN ({marks})"), params_from_iter(moved_args.iter()))?;
            tx.execute(
                &format!(
                    "UPDATE feedback SET issue_id = ?1 WHERE issue_id = ?2 AND associated_event_id IN (SELECT event_id FROM events WHERE issue_id = ?2 AND primary_hash IN ({}))",
                    (0..hashes.len()).map(|i| format!("?{}", i + 3)).collect::<Vec<_>>().join(",")
                ),
                params_from_iter(moved_args.iter()),
            )?;
            tx.execute(&format!("UPDATE events SET issue_id = ? WHERE issue_id = ? AND primary_hash IN ({marks})"), params_from_iter(moved_args.iter()))?;
            rebuild(&tx, id)?;
            rebuild(&tx, new_id)?;
            add_activity(&tx, id, "unmerge_source", json!({"destination_id": new_id.to_string(), "fingerprints": hashes}), user)?;
            add_activity(&tx, new_id, "unmerge_destination", json!({"source_id": id.to_string(), "fingerprints": hashes}), user)?;
            tx.commit()?;
            Ok(Ok((new_id, short, moving)))
        })
        .await??;
    let (new_id, short, moved) = out;
    Ok((StatusCode::ACCEPTED, Json(json!({"id": new_id.to_string(), "shortId": short_id(&slug, short), "events": moved}))).into_response())
}
