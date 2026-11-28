//! Reprocessing: an event that arrived before its debug files is symbolicated again once they are
//! uploaded. The stored event keeps the raw values (method tokens, IL offsets, the minidump on
//! disk), so the same steps run again on it.
//!
//! The event stays in its issue. If the better stack produces new grouping hashes, they are added
//! to that issue, so later events with resolved stacks keep joining it (Sentry would move the
//! event; for a game's few crash signatures continuity is the more useful choice).

use std::sync::Arc;

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::app::App;
use crate::db::{pack, unpack};
use crate::process::{managed, native, normalize};
use crate::worker::{Job, enqueue};

/// Queues reprocessing for every event of the project that waits for `debug_id`.
pub async fn schedule_for_debug_id(app: &App, project_id: i64, debug_id: &str) -> anyhow::Result<usize> {
    let pattern = format!("%\"{}\"%", debug_id.to_lowercase());
    let rows: Vec<i64> = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT id FROM events WHERE project_id = ? AND missing_debug_ids IS NOT NULL AND lower(missing_debug_ids) LIKE ?",
            )?;
            let ids = st.query_map(params![project_id, pattern], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?;
            Ok(ids)
        })
        .await?;
    for id in &rows {
        enqueue(app, "reprocess", Some(project_id), json!({ "event_row_id": id }), None).await?;
    }
    Ok(rows.len())
}

pub async fn run(app: &Arc<App>, job: &Job) -> anyhow::Result<()> {
    let row_id = job.payload.get("event_row_id").and_then(Value::as_i64).ok_or_else(|| anyhow::anyhow!("no event row"))?;
    let Some((project_id, issue_id, event_id, blob)) = app
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT project_id, issue_id, event_id, data FROM events WHERE id = ?",
                [row_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, String>(2)?, r.get::<_, Vec<u8>>(3)?)),
            )
            .optional()?)
        })
        .await?
    else {
        return Ok(()); // deleted meanwhile
    };
    let mut event = unpack(&blob)?;
    let p = &app.processor;

    // Native: run the stored minidump again.
    let eid = event_id.clone();
    let dump: Option<String> = app
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT path FROM attachments WHERE project_id = ? AND event_id = ? AND attachment_type = 'event.minidump' LIMIT 1",
                params![project_id, eid],
                |r| r.get(0),
            )
            .optional()?)
        })
        .await?;
    if let (Some(path), Some(cfg)) = (dump, &p.symbolicator)
        && let Ok(bytes) = tokio::fs::read(&path).await
    {
        let resp = native::symbolicate_minidump(&p.http, cfg, bytes).await?;
        native::merge_minidump_response(&mut event, &resp)?;
        if let Some(errs) = event.get_mut("errors").and_then(Value::as_array_mut) {
            errs.retain(|e| e.get("type").and_then(Value::as_str) != Some("native_symbolicator_failed"));
        }
    }

    let managed_result = managed::symbolicate_managed(&mut event, &p.store, &p.ppdb);
    let mut missing = managed_result.missing;
    missing.extend(crate::process::missing_native_debug_ids_pub(&event));
    let settings = app
        .db
        .call(move |c| Ok(crate::db::project_by_id(c, project_id)?.map(|p| p.settings)))
        .await?
        .unwrap_or_default();
    let grouper = p.grouper.for_project(&settings);
    grouper.prepare(&mut event);
    let grouping = grouper.group(&event);
    let summary = normalize::summarize(&event);
    let tags = normalize::derive_tags(&event);
    let tags_json = Value::Object(tags.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect());
    let missing_json = (!missing.is_empty()).then(|| serde_json::to_string(&missing).unwrap());

    app.db
        .call(move |c| {
            let tx = c.transaction()?;
            tx.execute(
                "UPDATE events SET data = ?, title = ?, culprit = ?, tags = ?, missing_debug_ids = ? WHERE id = ?",
                params![pack(&event), summary.title, summary.culprit, tags_json.to_string(), missing_json, row_id],
            )?;
            if let Some(issue_id) = issue_id {
                for h in &grouping.hashes {
                    tx.execute(
                        "INSERT INTO grouphashes (project_id, hash, issue_id) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
                        params![project_id, h, issue_id],
                    )?;
                }
                // The issue shows what its newest event says.
                let newest: Option<i64> = tx
                    .query_row("SELECT id FROM events WHERE issue_id = ? ORDER BY timestamp DESC LIMIT 1", [issue_id], |r| r.get(0))
                    .optional()?;
                if newest == Some(row_id) {
                    tx.execute(
                        "UPDATE issues SET title = ?, culprit = ?, metadata = ? WHERE id = ?",
                        params![summary.title, summary.culprit, summary.metadata.to_string(), issue_id],
                    )?;
                }
                crate::process::issues::add_activity(&tx, issue_id, "reprocess", json!({"event_id": event_id}), None)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
}
