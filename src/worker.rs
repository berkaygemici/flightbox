//! The background worker: takes queued jobs (spooled envelopes, reprocessing, cleanup) off the
//! `jobs` table one at a time. One worker keeps memory flat and event order stable; ingest only
//! writes the envelope to disk, so a slow minidump never blocks the SDKs.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::app::App;
use crate::db::{now_ms, now_s, project_by_id};
use crate::envelope::Envelope;

pub const MAX_ATTEMPTS: i64 = 5;

#[derive(Debug, Clone)]
pub struct Job {
    pub id: i64,
    pub kind: String,
    pub project_id: Option<i64>,
    pub payload: Value,
    pub path: Option<String>,
    pub attempts: i64,
}

/// Queues a job and wakes the worker.
pub async fn enqueue(app: &App, kind: &str, project_id: Option<i64>, payload: Value, path: Option<String>) -> anyhow::Result<i64> {
    let kind = kind.to_string();
    let id = app
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO jobs (kind, project_id, payload, path, created_at) VALUES (?, ?, ?, ?, ?)",
                params![kind, project_id, payload.to_string(), path, now_s()],
            )?;
            Ok(c.last_insert_rowid())
        })
        .await?;
    app.jobs.notify_one();
    Ok(id)
}

async fn next_job(app: &App) -> anyhow::Result<Option<Job>> {
    app.db
        .call(|c| {
            Ok(c.query_row(
                "SELECT id, kind, project_id, payload, path, attempts FROM jobs WHERE run_after <= ? ORDER BY id LIMIT 1",
                [now_s()],
                |r| {
                    Ok(Job {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        project_id: r.get(2)?,
                        payload: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(Value::Null),
                        path: r.get(4)?,
                        attempts: r.get(5)?,
                    })
                },
            )
            .optional()?)
        })
        .await
}

/// Runs one job; returns false when the queue was empty.
pub async fn run_once(app: &Arc<App>) -> anyhow::Result<bool> {
    let Some(job) = next_job(app).await? else {
        return Ok(false);
    };
    let result = run_job(app, &job).await;
    let id = job.id;
    match result {
        Ok(()) => {
            if let Some(p) = &job.path {
                let _ = tokio::fs::remove_file(p).await;
            }
            app.db.call(move |c| Ok(c.execute("DELETE FROM jobs WHERE id = ?", [id])?)).await?;
        }
        Err(e) => {
            let attempts = job.attempts + 1;
            tracing::warn!(job = id, kind = %job.kind, attempts, "job failed: {e:#}");
            if attempts >= MAX_ATTEMPTS {
                // Keep the payload for inspection instead of retrying forever.
                if let Some(p) = &job.path {
                    let failed = app.config.data_dir.join("failed");
                    let _ = tokio::fs::create_dir_all(&failed).await;
                    let name = PathBuf::from(p).file_name().map(|n| n.to_owned()).unwrap_or_default();
                    let _ = tokio::fs::rename(p, failed.join(name)).await;
                }
                app.db.call(move |c| Ok(c.execute("DELETE FROM jobs WHERE id = ?", [id])?)).await?;
            } else {
                let err = format!("{e:#}");
                let delay = 10i64 * (1 << attempts);
                app.db
                    .call(move |c| {
                        Ok(c.execute(
                            "UPDATE jobs SET attempts = ?, run_after = ?, last_error = ? WHERE id = ?",
                            params![attempts, now_s() + delay, err, id],
                        )?)
                    })
                    .await?;
            }
        }
    }
    Ok(true)
}

async fn run_job(app: &Arc<App>, job: &Job) -> anyhow::Result<()> {
    match job.kind.as_str() {
        "envelope" => {
            let path = job.path.as_ref().ok_or_else(|| anyhow::anyhow!("envelope job without path"))?;
            let data = tokio::fs::read(path).await?;
            let env = Envelope::parse(Bytes::from(data))?;
            let project_id = job.project_id.ok_or_else(|| anyhow::anyhow!("envelope job without project"))?;
            let project = app
                .db
                .call(move |c| Ok(project_by_id(c, project_id)?))
                .await?
                .ok_or_else(|| anyhow::anyhow!("project {project_id} is gone"))?;
            let received = job.payload.get("received_ms").and_then(Value::as_i64).unwrap_or_else(now_ms);
            let report = app.processor.process_envelope(&project, env, received).await?;
            for ev in &report.events {
                tracing::info!(
                    project = %project.slug,
                    event_id = %ev.event_id,
                    issue = ev.outcome.short_id,
                    new = ev.outcome.is_new_issue,
                    regression = ev.outcome.is_regression,
                    "{}",
                    ev.title
                );
            }
            crate::alerts::on_report(app, &project, &report).await?;
            Ok(())
        }
        "reprocess" => crate::reprocess::run(app, job).await,
        "cleanup" => crate::retention::run(app).await,
        other => {
            tracing::warn!("unknown job kind {other}");
            Ok(())
        }
    }
}

/// The worker loop. Also schedules the hourly retention cleanup and checks metric alerts every
/// minute.
pub async fn run(app: Arc<App>) {
    let mut last_cleanup = 0i64;
    let mut last_metrics = 0i64;
    loop {
        if now_s() - last_cleanup > 3600 {
            last_cleanup = now_s();
            let _ = enqueue(&app, "cleanup", None, json!({}), None).await;
        }
        if now_s() - last_metrics >= 60 {
            last_metrics = now_s();
            if let Err(e) = crate::alerts::check_metrics(&app).await {
                tracing::warn!("metric alerts: {e:#}");
            }
        }
        match run_once(&app).await {
            Ok(true) => continue,
            Ok(false) => {
                let _ = tokio::time::timeout(Duration::from_secs(5), app.jobs.notified()).await;
            }
            Err(e) => {
                tracing::error!("worker error: {e:#}");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

/// Runs queued jobs until the queue is empty (tests and the `process` CLI).
pub async fn drain(app: &Arc<App>) -> anyhow::Result<usize> {
    let mut n = 0;
    while run_once(app).await? {
        n += 1;
    }
    Ok(n)
}
