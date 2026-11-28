//! Event processing: everything that happens to an envelope after ingest accepted it.

pub mod filters;
pub mod issues;
pub mod managed;
pub mod native;
pub mod normalize;
pub mod scrub;
pub mod sessions;

use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use rusqlite::params;
use serde_json::{Value, json};

use crate::db::{Db, ProjectRow, now_ms, now_s};
use crate::difs::DifStore;
use crate::envelope::{Envelope, Item};
use crate::grouping::Grouper;

use self::issues::{EventToSave, SaveOutcome};
use self::managed::PpdbCache;
use self::native::SymbolicatorConfig;
use self::normalize::{NormalizeInput, derive_tags, is_crash, normalize, normalize_event_id, summarize, user_key};

pub struct Processor {
    pub db: Db,
    pub store: DifStore,
    pub data_dir: PathBuf,
    pub grouper: Grouper,
    pub ppdb: PpdbCache,
    pub symbolicator: Option<SymbolicatorConfig>,
    pub http: reqwest::Client,
}

/// What processing one envelope did, for logs, tests and alerting.
#[derive(Debug, Default, Clone)]
pub struct Report {
    pub events: Vec<SavedEvent>,
    pub sessions: usize,
    pub feedback: usize,
    pub attachments: usize,
    pub dropped_items: Vec<String>,
    /// Events an inbound filter dropped.
    pub filtered: usize,
}

#[derive(Debug, Clone)]
pub struct SavedEvent {
    pub event_id: String,
    pub outcome: SaveOutcome,
    pub title: String,
    pub is_crash: bool,
    pub native_error: Option<String>,
}

/// Item types the Unity SDK sends that flightbox does not store (performance, profiling, logs…).
const IGNORED_ITEM_TYPES: &[&str] = &[
    "transaction",
    "profile",
    "profile_chunk",
    "replay_event",
    "replay_recording",
    "replay_video",
    "check_in",
    "span",
    "log",
    "otel_log",
    "trace_metric",
    "statsd",
    "metric_buckets",
];

impl Processor {
    pub fn attachments_dir(&self) -> PathBuf {
        self.data_dir.join("attachments")
    }

    pub async fn process_envelope(&self, project: &ProjectRow, env: Envelope, received_ms: i64) -> anyhow::Result<Report> {
        let mut report = Report::default();
        let header_event_id = env.event_id().and_then(normalize_event_id);
        let trace_release = env.headers.get("trace").and_then(|t| t.get("release")).and_then(Value::as_str).map(str::to_string);
        let trace_env = env.headers.get("trace").and_then(|t| t.get("environment")).and_then(Value::as_str).map(str::to_string);

        let mut event_item: Option<Item> = None;
        let mut attachments: Vec<Item> = Vec::new();
        let mut rest: Vec<Item> = Vec::new();
        for item in env.items {
            match item.ty() {
                "event" | "security" if event_item.is_none() => event_item = Some(item),
                "attachment" => attachments.push(item),
                _ => rest.push(item),
            }
        }

        if let Some(item) = event_item {
            let mut event: Value = serde_json::from_slice(&item.payload).unwrap_or_else(|_| json!({}));
            let event_id = event
                .get("event_id")
                .and_then(Value::as_str)
                .and_then(normalize_event_id)
                .or(header_event_id.clone())
                .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
            // Inbound filters run first, on the event as sent, as Relay filters before processing:
            // a dropped event costs no symbolication and stores nothing, its attachments included.
            let filters = filters::InboundFilters::from_project_settings(&project.settings);
            if let Some(reason) = (!filters.is_empty()).then(|| filters.check(&event, trace_release.as_deref())).flatten() {
                self.record_outcome(project.id, received_ms, "error", "filtered", reason, 1).await?;
                report.filtered += 1;
            } else {
                let saved = self
                    .process_event(project, &event_id, &mut event, &attachments, received_ms, trace_release.as_deref(), trace_env.as_deref())
                    .await?;
                report.attachments += attachments.len();
                report.events.push(saved);
            }
        } else if !attachments.is_empty() {
            // Attachments sent on their own belong to the envelope's event.
            if let Some(eid) = &header_event_id {
                self.store_attachments(project, eid, &attachments).await?;
                report.attachments += attachments.len();
            } else {
                report.dropped_items.extend(attachments.iter().map(|_| "attachment".to_string()));
            }
        }

        for item in rest {
            match item.ty() {
                "session" => {
                    let payload: Value = serde_json::from_slice(&item.payload).unwrap_or(Value::Null);
                    let pid = project.id;
                    let ok = self
                        .db
                        .call(move |c| Ok(sessions::apply_session_update(c, pid, &payload, received_ms).is_ok()))
                        .await?;
                    if ok {
                        report.sessions += 1;
                    } else {
                        report.dropped_items.push("session".into());
                    }
                }
                "sessions" => {
                    let payload: Value = serde_json::from_slice(&item.payload).unwrap_or(Value::Null);
                    let pid = project.id;
                    let n = self
                        .db
                        .call(move |c| Ok(sessions::apply_session_aggregates(c, pid, &payload).unwrap_or(0)))
                        .await?;
                    report.sessions += n;
                }
                "feedback" | "user_report" => {
                    if self.save_feedback(project, &item, received_ms).await? {
                        report.feedback += 1;
                    } else {
                        report.dropped_items.push(item.ty().to_string());
                    }
                }
                "client_report" => {
                    let payload: Value = serde_json::from_slice(&item.payload).unwrap_or(Value::Null);
                    self.save_client_report(project.id, &payload, received_ms).await?;
                }
                t if IGNORED_ITEM_TYPES.contains(&t) => report.dropped_items.push(t.to_string()),
                t => report.dropped_items.push(t.to_string()),
            }
        }
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn process_event(
        &self,
        project: &ProjectRow,
        event_id: &str,
        event: &mut Value,
        attachments: &[Item],
        received_ms: i64,
        fallback_release: Option<&str>,
        fallback_environment: Option<&str>,
    ) -> anyhow::Result<SavedEvent> {
        // Native crash: the minidump decides the stack.
        let mut native_error = None;
        // Native frames the client already walked (Sentry runs this before the minidump).
        if let Some(cfg) = &self.symbolicator
            && let Err(e) = native::symbolicate_event_stacktraces(&self.http, cfg, event).await
        {
            tracing::warn!(event_id, "native stack traces not symbolicated: {e:#}");
            push_error(event, "native_symbolicator_failed", &e.to_string());
        }
        if let Some(md) = attachments.iter().find(|a| a.attachment_type() == "event.minidump") {
            native::write_minidump_placeholder(event);
            match &self.symbolicator {
                Some(cfg) => match native::symbolicate_minidump(&self.http, cfg, md.payload.to_vec()).await {
                    Ok(resp) => {
                        if let Err(e) = native::merge_minidump_response(event, &resp) {
                            native_error = Some(e.to_string());
                        }
                    }
                    Err(e) => native_error = Some(format!("symbolicator unreachable: {e}")),
                },
                None => native_error = Some("no symbolicator configured".into()),
            }
            if let Some(err) = &native_error {
                tracing::warn!(event_id, "minidump not processed: {err}");
                push_error(event, "native_symbolicator_failed", err);
            }
        }

        let ts = normalize(
            event,
            &NormalizeInput {
                event_id,
                received_ms,
                fallback_release,
                fallback_environment,
            },
        );
        let managed = managed::symbolicate_managed(event, &self.store, &self.ppdb);
        let mut missing = managed.missing.clone();
        missing.extend(missing_native_debug_ids_pub(event));
        // Before anything is stored or derived from the event (tags, users, grouping).
        scrub::scrub_event(event, &scrub::ScrubConfig::from_project_settings(&project.settings));
        let grouper = self.grouper.for_project(&project.settings);
        grouper.prepare(event);
        let grouping = grouper.group(event);
        let summary = summarize(event);
        let tags = derive_tags(event);
        let ukey = user_key(event);
        let crash = is_crash(event);

        let project_id = project.id;
        let org_id = project.org_id;
        let ev = event.clone();
        let eid = event_id.to_string();
        let summary2 = summary.clone();
        let outcome = self
            .db
            .call(move |c| {
                issues::save_event(
                    c,
                    &EventToSave {
                        project_id,
                        org_id,
                        event_id: &eid,
                        event: &ev,
                        timestamp_ms: ts,
                        received_ms,
                        grouping: &grouping,
                        summary: &summary2,
                        tags: &tags,
                        user_key: ukey.as_deref(),
                        is_crash: crash,
                        missing_debug_ids: &missing,
                    },
                )
            })
            .await?;
        if !outcome.duplicate {
            self.store_attachments(project, event_id, attachments).await?;
        }
        self.record_outcome(project.id, received_ms, "error", "accepted", "", 1).await?;
        Ok(SavedEvent {
            event_id: event_id.to_string(),
            title: summary.title,
            is_crash: crash,
            native_error,
            outcome,
        })
    }

    async fn store_attachments(&self, project: &ProjectRow, event_id: &str, items: &[Item]) -> anyhow::Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let dir = self.attachments_dir().join(project.id.to_string()).join(&event_id[..2.min(event_id.len())]).join(event_id);
        tokio::fs::create_dir_all(&dir).await?;
        let mut rows = Vec::new();
        let scrub_cfg = scrub::ScrubConfig::from_project_settings(&project.settings);
        for (i, a) in items.iter().enumerate() {
            let name = a.filename().unwrap_or("attachment").to_string();
            let safe: String = name
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
                .collect();
            let path = dir.join(format!("{i}-{safe}"));
            let scrubbed = scrub::scrub_text_attachment(&name, a.content_type(), &a.payload, &scrub_cfg);
            let data: &[u8] = scrubbed.as_deref().unwrap_or(&a.payload);
            tokio::fs::write(&path, data).await?;
            let sha1 = {
                use sha1::Digest;
                hex::encode(sha1::Sha1::digest(data))
            };
            let is_dump = a.attachment_type() == "event.minidump";
            let retention_days = if is_dump { project.minidump_retention_days } else { project.event_retention_days };
            rows.push((
                name,
                a.content_type().map(str::to_string),
                a.attachment_type().to_string(),
                data.len() as i64,
                sha1,
                path.to_string_lossy().to_string(),
                now_s() + retention_days * 86400,
            ));
        }
        let pid = project.id;
        let eid = event_id.to_string();
        self.db
            .call(move |c| {
                for (name, ct, at, size, sha1, path, expires) in rows {
                    c.execute(
                        "INSERT INTO attachments (project_id, event_id, name, content_type, attachment_type, size, sha1, path, created_at, expires_at)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        params![pid, eid, name, ct, at, size, sha1, path, now_s(), expires],
                    )?;
                }
                Ok(())
            })
            .await
    }

    /// `feedback` (new, an event with `contexts.feedback`) and `user_report` (legacy) items.
    async fn save_feedback(&self, project: &ProjectRow, item: &Item, received_ms: i64) -> anyhow::Result<bool> {
        let v: Value = match serde_json::from_slice(&item.payload) {
            Ok(v) => v,
            Err(_) => return Ok(false),
        };
        let (fid, assoc, name, email, message, url, release, environment) = if item.ty() == "feedback" {
            let fb = v.pointer("/contexts/feedback").cloned().unwrap_or(Value::Null);
            (
                v.get("event_id").and_then(Value::as_str).and_then(normalize_event_id),
                fb.get("associated_event_id").and_then(Value::as_str).and_then(normalize_event_id),
                fb.get("name").and_then(Value::as_str).map(str::to_string),
                fb.get("contact_email").and_then(Value::as_str).map(str::to_string),
                fb.get("message").and_then(Value::as_str).map(str::to_string),
                fb.get("url").and_then(Value::as_str).map(str::to_string),
                v.get("release").and_then(Value::as_str).map(str::to_string),
                v.get("environment").and_then(Value::as_str).map(str::to_string),
            )
        } else {
            (
                None,
                v.get("event_id").and_then(Value::as_str).and_then(normalize_event_id),
                v.get("name").and_then(Value::as_str).map(str::to_string),
                v.get("email").and_then(Value::as_str).map(str::to_string),
                v.get("comments").and_then(Value::as_str).map(str::to_string),
                None,
                None,
                None,
            )
        };
        let Some(message) = message.filter(|m| !m.trim().is_empty()) else {
            return Ok(false);
        };
        let fid = fid.unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        let pid = project.id;
        let data = v.clone();
        self.db
            .call(move |c| {
                let issue_id: Option<i64> = match &assoc {
                    Some(a) => c
                        .query_row("SELECT issue_id FROM events WHERE project_id = ? AND event_id = ?", params![pid, a], |r| r.get(0))
                        .ok()
                        .flatten(),
                    None => None,
                };
                c.execute(
                    "INSERT INTO feedback (project_id, feedback_id, associated_event_id, issue_id, name, email, message, url, release, environment, created_at, data)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (project_id, feedback_id) DO NOTHING",
                    params![pid, fid, assoc, issue_id, name, email, message, url, release, environment, received_ms / 1000, data.to_string()],
                )?;
                Ok(())
            })
            .await?;
        Ok(true)
    }

    /// Client reports: what the SDK dropped itself (rate limits, queue overflow, before_send…).
    async fn save_client_report(&self, project_id: i64, v: &Value, received_ms: i64) -> anyhow::Result<()> {
        let hour = v
            .get("timestamp")
            .and_then(normalize::parse_timestamp_ms)
            .unwrap_or(received_ms)
            / 1000
            / 3600
            * 3600;
        let mut rows = Vec::new();
        for (key, outcome) in [("discarded_events", "client_discard"), ("rate_limited_events", "rate_limited"), ("filtered_events", "filtered")] {
            for d in v.get(key).and_then(Value::as_array).into_iter().flatten() {
                let reason = d.get("reason").and_then(Value::as_str).unwrap_or("").to_string();
                let category = d.get("category").and_then(Value::as_str).unwrap_or("error").to_string();
                let q = d.get("quantity").and_then(Value::as_i64).unwrap_or(0);
                if q > 0 {
                    rows.push((category, outcome.to_string(), reason, q));
                }
            }
        }
        self.db
            .call(move |c| {
                for (cat, out, reason, q) in rows {
                    add_outcome(c, project_id, hour, &cat, &out, &reason, q)?;
                }
                Ok(())
            })
            .await
    }

    pub async fn record_outcome(&self, project_id: i64, at_ms: i64, category: &str, outcome: &str, reason: &str, q: i64) -> anyhow::Result<()> {
        let (c2, o2, r2) = (category.to_string(), outcome.to_string(), reason.to_string());
        self.db
            .call(move |c| {
                add_outcome(c, project_id, at_ms / 1000 / 3600 * 3600, &c2, &o2, &r2, q)?;
                Ok(())
            })
            .await
    }
}

pub fn add_outcome(c: &rusqlite::Connection, project_id: i64, hour: i64, category: &str, outcome: &str, reason: &str, q: i64) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO outcomes (project_id, hour, category, outcome, reason, quantity) VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT (project_id, hour, category, outcome, reason) DO UPDATE SET quantity = quantity + excluded.quantity",
        params![project_id, hour, category, outcome, reason, q],
    )?;
    Ok(())
}

fn push_error(event: &mut Value, ty: &str, message: &str) {
    let obj = event.as_object_mut().expect("event object");
    let errors = obj.entry("errors").or_insert_with(|| json!([]));
    if let Some(a) = errors.as_array_mut() {
        a.push(json!({"type": ty, "message": message}));
    }
}

/// Debug ids of native modules Symbolicator could not find symbols for, excluding the OS's own
/// libraries (nobody can upload those; Microsoft's server is queried directly).
pub fn missing_native_debug_ids_pub(event: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for img in event.pointer("/debug_meta/images").and_then(Value::as_array).into_iter().flatten() {
        if img.get("type").and_then(Value::as_str) == Some("pe_dotnet") {
            continue;
        }
        if img.get("debug_status").and_then(Value::as_str) != Some("missing") {
            continue;
        }
        let file = img.get("code_file").and_then(Value::as_str).unwrap_or("").replace('\\', "/").to_lowercase();
        if file.starts_with("c:/windows/") || file.starts_with("/system/") || file.starts_with("/usr/lib/") || file.contains("/windows/system32/") {
            continue;
        }
        if let Some(id) = img.get("debug_id").and_then(Value::as_str) {
            out.push(id.to_string());
        }
    }
    out
}

/// Converts what crashpad uploads to `/minidump/` into an envelope: the event (from the `sentry`
/// field, `sentry[...]` fields or sentry-native's `__sentry-event` msgpack attachment),
/// breadcrumbs (`__sentry-breadcrumb1/2`, msgpack), the minidump and any other files. Follows
/// Relay's `relay-server/src/endpoints/minidump.rs` and `utils/native.rs`.
pub fn minidump_upload_to_envelope(parts: Vec<FormPart>, received_ms: i64) -> anyhow::Result<Envelope> {
    let mut event = json!({});
    let mut minidump: Option<Bytes> = None;
    let mut files: Vec<Item> = Vec::new();
    let mut crumb_files: Vec<Vec<Value>> = Vec::new();
    for part in parts {
        match (part.name.as_str(), part.filename.as_deref()) {
            ("upload_file_minidump", _) => minidump = Some(part.data),
            ("sentry", None) => {
                if let Ok(v) = serde_json::from_slice::<Value>(&part.data) {
                    merge_objects(&mut event, v);
                }
            }
            (n, None) if n.starts_with("sentry[") => {
                // sentry[tags][key]=value style fields.
                let path: Vec<&str> = n.trim_start_matches("sentry").split(['[', ']']).filter(|s| !s.is_empty()).collect();
                let value = String::from_utf8_lossy(&part.data).to_string();
                set_nested(&mut event, &path, Value::String(value));
            }
            ("__sentry-event", _) => {
                if let Ok(v) = rmp_serde::from_slice::<Value>(&part.data) {
                    merge_objects(&mut event, v);
                }
            }
            (n, _) if n.starts_with("__sentry-breadcrumb") => crumb_files.push(msgpack_stream(&part.data)),
            (n, Some(f)) => {
                let it = Item::new("attachment", part.data)
                    .with_header("filename", f)
                    .with_header("attachment_type", "event.attachment")
                    .with_header("name", n);
                files.push(it);
            }
            _ => {}
        }
    }
    let minidump = minidump.ok_or_else(|| anyhow::anyhow!("missing upload_file_minidump"))?;
    anyhow::ensure!(minidump.starts_with(b"MDMP") || minidump.starts_with(b"PMDM"), "not a minidump");
    // sentry-native keeps breadcrumbs in two ring files; as in Relay
    // (`processing/errors/utils/attachment.rs`): the file whose first breadcrumb is older goes
    // first, and the result keeps as many as the longer file holds, newest last.
    if !crumb_files.is_empty() {
        let first_ts = |f: &Vec<Value>| f.iter().find_map(|b| b.get("timestamp").and_then(normalize::parse_timestamp_ms));
        crumb_files.sort_by_key(|f| first_ts(f).unwrap_or(i64::MAX));
        let max_len = crumb_files.iter().map(Vec::len).max().unwrap_or(0);
        let mut all: Vec<Value> = crumb_files.into_iter().flatten().collect();
        if all.len() > max_len {
            all.drain(0..all.len() - max_len);
        }
        if !all.is_empty() {
            event["breadcrumbs"] = json!({ "values": all });
        }
    }
    if event.get("timestamp").is_none() {
        event["timestamp"] = json!(received_ms as f64 / 1000.0);
    }
    let event_id = event
        .get("event_id")
        .and_then(Value::as_str)
        .and_then(normalize_event_id)
        .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
    event["event_id"] = json!(event_id);
    let mut headers = serde_json::Map::new();
    headers.insert("event_id".into(), json!(event_id));
    let mut env = Envelope::new(headers);
    env.items.push(Item::new("event", serde_json::to_vec(&event)?));
    env.items.push(
        Item::new("attachment", minidump)
            .with_header("attachment_type", "event.minidump")
            .with_header("filename", "minidump.dmp"),
    );
    env.items.extend(files);
    Ok(env)
}

/// Reads every msgpack value in `data` (sentry-native appends one per breadcrumb).
fn msgpack_stream(data: &[u8]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut cursor = std::io::Cursor::new(data);
    while (cursor.position() as usize) < data.len() {
        let mut de = rmp_serde::Deserializer::new(&mut cursor);
        match serde::Deserialize::deserialize(&mut de) {
            Ok(Value::Array(a)) => out.extend(a),
            Ok(v @ Value::Object(_)) => out.push(v),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct FormPart {
    pub name: String,
    pub filename: Option<String>,
    pub data: Bytes,
}

fn merge_objects(into: &mut Value, from: Value) {
    match (into, from) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                match a.get_mut(&k) {
                    Some(existing) if existing.is_object() && v.is_object() => merge_objects(existing, v),
                    _ => {
                        a.insert(k, v);
                    }
                }
            }
        }
        (a, b) => *a = b,
    }
}

fn set_nested(v: &mut Value, path: &[&str], value: Value) {
    if path.is_empty() {
        *v = value;
        return;
    }
    if !v.is_object() {
        *v = json!({});
    }
    let obj = v.as_object_mut().expect("object");
    let child = obj.entry(path[0].to_string()).or_insert_with(|| json!({}));
    set_nested(child, &path[1..], value);
}

/// Shared handle used by the server and the worker.
pub type SharedProcessor = Arc<Processor>;

pub fn received_now() -> i64 {
    now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crashpad_upload_becomes_envelope() {
        let event = rmp_serde::to_vec_named(&json!({"event_id": "52e7b2bc-6f34-49f5-70ac-0b393346815b", "release": "g@1", "level": "fatal"})).unwrap();
        // Two ring files; the second holds the older breadcrumbs.
        let crumbs = rmp_serde::to_vec_named(&json!({"timestamp": "2026-11-28T02:22:37Z", "message": "b"})).unwrap();
        let older = rmp_serde::to_vec_named(&json!({"timestamp": "2026-11-28T02:22:36Z", "message": "a"})).unwrap();
        let parts = vec![
            FormPart { name: "upload_file_minidump".into(), filename: Some("x.dmp".into()), data: Bytes::from_static(b"MDMP\x93\xa7rest") },
            FormPart { name: "__sentry-event".into(), filename: Some("__sentry-event".into()), data: Bytes::from(event) },
            FormPart { name: "__sentry-breadcrumb1".into(), filename: Some("__sentry-breadcrumb1".into()), data: Bytes::from(crumbs) },
            FormPart { name: "__sentry-breadcrumb2".into(), filename: Some("__sentry-breadcrumb2".into()), data: Bytes::from(older) },
            FormPart { name: "sentry[tags][shard]".into(), filename: None, data: Bytes::from_static(b"eu") },
            FormPart { name: "Player.log".into(), filename: Some("Player.log".into()), data: Bytes::from_static(b"log") },
        ];
        let env = minidump_upload_to_envelope(parts, 1000).unwrap();
        assert_eq!(env.event_id(), Some("52e7b2bc6f3449f570ac0b393346815b"));
        let ev: Value = serde_json::from_slice(&env.items[0].payload).unwrap();
        assert_eq!(ev["release"], "g@1");
        assert_eq!(ev["tags"]["shard"], "eu");
        assert_eq!(ev["breadcrumbs"]["values"][0]["message"], "b", "newest kept");
        assert_eq!(ev["breadcrumbs"]["values"].as_array().unwrap().len(), 1, "as many as the longer file");
        assert_eq!(env.items[1].attachment_type(), "event.minidump");
        assert_eq!(env.items[2].filename(), Some("Player.log"));
    }

    #[test]
    fn real_sentry_native_crashpad_files() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/crashlab-win");
        let parts = vec![
            FormPart { name: "upload_file_minidump".into(), filename: Some("m.dmp".into()), data: Bytes::from_static(b"MDMP....") },
            FormPart { name: "__sentry-event".into(), filename: Some("__sentry-event".into()), data: Bytes::from(std::fs::read(format!("{dir}/__sentry-event")).unwrap()) },
            FormPart { name: "__sentry-breadcrumb1".into(), filename: Some("__sentry-breadcrumb1".into()), data: Bytes::from(std::fs::read(format!("{dir}/__sentry-breadcrumb1")).unwrap()) },
            FormPart { name: "__sentry-breadcrumb2".into(), filename: Some("__sentry-breadcrumb2".into()), data: Bytes::new() },
        ];
        let env = minidump_upload_to_envelope(parts, 0).unwrap();
        let ev: Value = serde_json::from_slice(&env.items[0].payload).unwrap();
        assert_eq!(ev["release"], "crashlab@1.0.0");
        assert_eq!(ev["environment"], "playtest");
        assert_eq!(ev["level"], "fatal");
        assert_eq!(ev["contexts"]["gpu"]["name"], "NVIDIA GeForce GTX 470");
        let crumbs = ev["breadcrumbs"]["values"].as_array().unwrap();
        assert_eq!(crumbs.len(), 7, "all breadcrumbs of the stream");
        assert_eq!(crumbs[6]["message"], "crashlab: step native");
        assert_eq!(env.event_id(), Some("52e7b2bc6f3449f570ac0b393346815b"));
    }

    #[test]
    fn rejects_non_minidump() {
        let parts = vec![FormPart { name: "upload_file_minidump".into(), filename: None, data: Bytes::from_static(b"nope") }];
        assert!(minidump_upload_to_envelope(parts, 0).is_err());
    }
}
