//! Retention: events and their attachments expire per project (`event_retention_days`),
//! minidumps earlier (`minidump_retention_days`; they hold pieces of a player's memory), and
//! issues without any remaining event go with them. Runs hourly from the worker.

use std::sync::Arc;

use rusqlite::params;

use crate::app::App;
use crate::db::now_s;

pub async fn run(app: &Arc<App>) -> anyhow::Result<()> {
    let now = now_s();
    let (files, events, issues) = app
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let mut files: Vec<String> = Vec::new();
            // Attachments past their own expiry (minidumps first of all).
            {
                let mut st = tx.prepare("SELECT path FROM attachments WHERE expires_at IS NOT NULL AND expires_at < ?")?;
                files.extend(st.query_map([now], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?);
            }
            tx.execute("DELETE FROM attachments WHERE expires_at IS NOT NULL AND expires_at < ?", [now])?;

            // Events past the project's retention, with their attachments.
            {
                let mut st = tx.prepare(
                    "SELECT a.path FROM attachments a JOIN events e ON e.project_id = a.project_id AND e.event_id = a.event_id
                     JOIN projects p ON p.id = e.project_id WHERE e.timestamp < (? - p.event_retention_days * 86400) * 1000",
                )?;
                files.extend(st.query_map([now], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?);
            }
            tx.execute(
                "DELETE FROM attachments WHERE id IN (SELECT a.id FROM attachments a JOIN events e ON e.project_id = a.project_id AND e.event_id = a.event_id
                 JOIN projects p ON p.id = e.project_id WHERE e.timestamp < (? - p.event_retention_days * 86400) * 1000)",
                [now],
            )?;
            let events = tx.execute(
                "DELETE FROM events WHERE id IN (SELECT e.id FROM events e JOIN projects p ON p.id = e.project_id
                 WHERE e.timestamp < (? - p.event_retention_days * 86400) * 1000)",
                [now],
            )?;
            // Issues whose every event expired.
            let issues = tx.execute(
                "DELETE FROM issues WHERE id IN (SELECT i.id FROM issues i JOIN projects p ON p.id = i.project_id
                 WHERE i.last_seen < ? - p.event_retention_days * 86400 AND NOT EXISTS (SELECT 1 FROM events e WHERE e.issue_id = i.id))",
                [now],
            )?;
            tx.execute("DELETE FROM issue_users WHERE issue_id NOT IN (SELECT id FROM issues)", [])?;
            tx.execute("DELETE FROM issue_tags WHERE issue_id NOT IN (SELECT id FROM issues)", [])?;
            tx.execute(
                "DELETE FROM issue_hourly WHERE hour < ? - (SELECT MAX(event_retention_days) FROM projects) * 86400",
                [now],
            )?;
            tx.execute(
                "DELETE FROM app_sessions WHERE (project_id, sid) IN (SELECT s.project_id, s.sid FROM app_sessions s JOIN projects p ON p.id = s.project_id
                 WHERE s.started < (? - p.event_retention_days * 86400) * 1000)",
                [now],
            )?;
            tx.execute("DELETE FROM session_aggregates WHERE bucket < ? - 90 * 86400", [now])?;
            tx.execute("DELETE FROM outcomes WHERE hour < ? - 90 * 86400", [now])?;
            tx.execute("DELETE FROM assemble_status WHERE updated_at < ?", params![now - 86400])?;
            tx.commit()?;
            Ok((files, events, issues))
        })
        .await?;
    for f in &files {
        let _ = tokio::fs::remove_file(f).await;
    }
    // Stale chunk uploads (never assembled) after a day.
    let chunks = app.config.data_dir.join("chunks");
    if let Ok(mut rd) = tokio::fs::read_dir(&chunks).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            if let Ok(m) = e.metadata().await
                && m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 86400)
            {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
    if events > 0 || issues > 0 || !files.is_empty() {
        tracing::info!(events, issues, files = files.len(), "retention cleanup");
    }
    Ok(())
}
