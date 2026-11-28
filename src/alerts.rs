//! Alert rules: when they fire, and the delivery log. Channel formats live in [`crate::notify`].
//!
//! A rule has conditions (any of them fires it), filters (all must match) and actions:
//!
//! ```json
//! {
//!   "name": "Crashes in the demo",
//!   "conditions": [
//!     {"type": "new_issue"},
//!     {"type": "regression"},
//!     {"type": "fatal"},
//!     {"type": "frequency", "count": 100, "window_minutes": 60},
//!     {"type": "users", "count": 20, "window_minutes": 60},
//!     {"type": "percent_sessions", "percent": 2.5, "window_minutes": 60},
//!     {"type": "escalating"},
//!     {"type": "crash_free_drop", "threshold": 99.5, "window_minutes": 60, "min_sessions": 50},
//!     {"type": "crash_free_users_drop", "threshold": 99.0, "window_minutes": 1440, "min_sessions": 50},
//!     {"type": "error_count", "count": 500, "window_minutes": 60},
//!     {"type": "user_count", "count": 50, "window_minutes": 60}
//!   ],
//!   "filters": {"environment": ["demo", "production"], "level": ["error", "fatal"],
//!               "age": {"newer_than_minutes": 1440}, "min_events": 10, "assigned": "unassigned",
//!               "priority": ["high"], "latest_release": true,
//!               "tags": [{"key": "os.name", "match": "eq", "value": "Windows"}],
//!               "attributes": [{"attribute": "exception.type", "match": "co", "value": "Null"}]},
//!   "actions": [{"type": "discord", "webhook_url": "https://discord.com/api/webhooks/..."},
//!               {"type": "webhook", "url": "https://example.com/hook", "secret": "..."}],
//!   "frequency_minutes": 30
//! }
//! ```
//!
//! `frequency_minutes` throttles a rule per issue, like Sentry's "action interval". Issue
//! conditions and filters mirror Sentry's (src/sentry/workflow_engine/handlers/condition/):
//! first seen, regression, escalating, level, events / users / percent of sessions in an interval;
//! issue age, occurrences, assignee, priority, latest release, tag and event attribute matches.
//! The metric conditions (crash-free sessions / users, error count, users with errors) are
//! checked every minute and on new data; they alert once when crossing the threshold and once
//! when they recover, like a Sentry metric alert going critical and then resolved.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::app::App;
use crate::db::{ProjectRow, now_ms, now_s};
use crate::process::Report;
use crate::process::sessions::release_health;

#[derive(Debug, Clone)]
pub struct Rule {
    pub id: i64,
    pub name: String,
    pub conditions: Vec<Value>,
    pub filters: Value,
    pub actions: Vec<Value>,
    pub frequency_minutes: i64,
}

/// Validates a rule body from the API; returns a normalized copy.
pub fn validate(body: &Value) -> Result<Value, String> {
    let name = body.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty()).ok_or("name is required")?;
    let conditions = body.get("conditions").and_then(Value::as_array).filter(|c| !c.is_empty()).ok_or("at least one condition is required")?;
    for c in conditions {
        let window = || -> Result<(), String> {
            c.get("window_minutes").and_then(Value::as_i64).filter(|n| (1..=7 * 1440).contains(n)).map(|_| ()).ok_or_else(|| "window_minutes must be 1..10080".to_string())
        };
        match c.get("type").and_then(Value::as_str) {
            Some("new_issue" | "regression" | "fatal" | "escalating") => {}
            Some(t @ ("frequency" | "users" | "error_count" | "user_count")) => {
                // "More than count": 0 means any.
                c.get("count").and_then(Value::as_i64).filter(|n| *n >= 0).ok_or(format!("{t} needs a count of 0 or more"))?;
                window()?;
            }
            Some("percent_sessions") => {
                c.get("percent").and_then(Value::as_f64).filter(|p| *p > 0.0 && *p <= 100.0).ok_or("percent_sessions needs percent 0..100")?;
                c.get("window_minutes").and_then(Value::as_i64).filter(|n| (1..=60).contains(n)).ok_or("percent_sessions needs window_minutes 1..60")?;
            }
            Some(t @ ("crash_free_drop" | "crash_free_users_drop")) => {
                c.get("threshold").and_then(Value::as_f64).filter(|t| (0.0..=100.0).contains(t)).ok_or(format!("{t} needs threshold 0..100"))?;
            }
            _ => return Err(format!("unknown condition {c}")),
        }
    }
    let actions = body.get("actions").and_then(Value::as_array).filter(|a| !a.is_empty()).ok_or("at least one action is required")?;
    let actions = actions.iter().map(crate::notify::validate_action).collect::<Result<Vec<_>, _>>()?;
    let filters = body.get("filters").cloned().unwrap_or(json!({}));
    if !filters.is_object() {
        return Err("filters must be an object".into());
    }
    validate_filters(&filters)?;
    let freq = body.get("frequency_minutes").and_then(Value::as_i64).unwrap_or(30);
    if !(1..=7 * 1440).contains(&freq) {
        return Err("frequency_minutes must be 1..10080".into());
    }
    Ok(json!({
        "name": name, "conditions": conditions, "filters": filters, "actions": actions, "frequency_minutes": freq,
        "enabled": body.get("enabled").and_then(Value::as_bool).unwrap_or(true),
    }))
}

/// Sentry's match types (src/sentry/workflow_engine/handlers/condition/utils/match.py).
const MATCH_TYPES: [&str; 12] = ["eq", "ne", "sw", "nsw", "ew", "new", "co", "nc", "is", "ns", "in", "nin"];

/// Event attributes a rule can test (Sentry's ATTR_CHOICES that a Unity event has).
const ATTRIBUTES: [&str; 14] = [
    "message", "platform", "environment", "type", "exception.type", "exception.value", "error.handled", "error.unhandled",
    "user.id", "sdk.name", "stacktrace.module", "stacktrace.filename", "stacktrace.abs_path", "stacktrace.package",
];

fn validate_filters(f: &Value) -> Result<(), String> {
    for (k, v) in f.as_object().into_iter().flatten() {
        match k.as_str() {
            "environment" | "level" | "priority" => {
                v.as_array().filter(|a| a.iter().all(Value::is_string)).ok_or(format!("filters.{k} must be a list of strings"))?;
            }
            "age" => {
                let o = v.as_object().ok_or("filters.age must be an object")?;
                let ok = o.iter().all(|(k, v)| matches!(k.as_str(), "older_than_minutes" | "newer_than_minutes") && v.as_i64().is_some_and(|n| n > 0));
                if o.is_empty() || !ok {
                    return Err("filters.age takes older_than_minutes and/or newer_than_minutes".into());
                }
            }
            "min_events" => {
                v.as_i64().filter(|n| *n > 0).ok_or("filters.min_events must be a positive number")?;
            }
            "assigned" => {
                let s = v.as_str().unwrap_or("");
                if !(s == "unassigned" || s == "anyone" || s.strip_prefix("user:").is_some_and(|id| id.parse::<i64>().is_ok())) {
                    return Err("filters.assigned is unassigned, anyone or user:<id>".into());
                }
            }
            "latest_release" => {
                v.as_bool().ok_or("filters.latest_release must be true or false")?;
            }
            "tags" | "attributes" => {
                let field = if k == "tags" { "key" } else { "attribute" };
                for m in v.as_array().ok_or(format!("filters.{k} must be a list"))? {
                    let name = m.get(field).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or(format!("filters.{k} needs {field}"))?;
                    if k == "attributes" && !ATTRIBUTES.contains(&name) {
                        return Err(format!("unknown attribute {name}; one of {}", ATTRIBUTES.join(", ")));
                    }
                    let mt = m.get("match").and_then(Value::as_str).unwrap_or("");
                    if !MATCH_TYPES.contains(&mt) {
                        return Err(format!("match must be one of {}", MATCH_TYPES.join(", ")));
                    }
                    if !matches!(mt, "is" | "ns") && m.get("value").and_then(Value::as_str).is_none() {
                        return Err(format!("filters.{k}: {mt} needs a value"));
                    }
                }
            }
            other => return Err(format!("unknown filter {other}")),
        }
    }
    Ok(())
}

/// Sentry's match_values, without regard to case as its tag and attribute filters compare.
fn match_values(values: &[String], mt: &str, want: &str) -> bool {
    let want = want.to_lowercase();
    let vals: Vec<String> = values.iter().map(|v| v.to_lowercase()).collect();
    let list = || want.split(',').map(str::trim).map(String::from).collect::<Vec<_>>();
    match mt {
        "eq" => vals.contains(&want),
        "ne" => !vals.contains(&want),
        "sw" => vals.iter().any(|v| v.starts_with(&want)),
        "nsw" => !vals.iter().any(|v| v.starts_with(&want)),
        "ew" => vals.iter().any(|v| v.ends_with(&want)),
        "new" => !vals.iter().any(|v| v.ends_with(&want)),
        "co" => vals.iter().any(|v| v.contains(&want)),
        "nc" => !vals.iter().any(|v| v.contains(&want)),
        "is" => !vals.is_empty(),
        "ns" => vals.is_empty(),
        "in" => vals.iter().any(|v| list().contains(v)),
        "nin" => !vals.iter().any(|v| list().contains(v)),
        _ => false,
    }
}

/// An event attribute's values (several for stack trace attributes: one per frame).
fn attribute_values(ev: &Value, attr: &str) -> Vec<String> {
    let s = |p: &str| ev.pointer(p).and_then(Value::as_str).map(String::from);
    let excs: Vec<&Value> = ev.pointer("/exception/values").and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default();
    let frames = || -> Vec<&Value> {
        excs.iter()
            .filter_map(|e| e.pointer("/stacktrace/frames").and_then(Value::as_array))
            .chain(ev.pointer("/threads/values").and_then(Value::as_array).into_iter().flatten().filter_map(|t| t.pointer("/stacktrace/frames").and_then(Value::as_array)))
            .flatten()
            .collect()
    };
    let out: Vec<Option<String>> = match attr {
        "message" => vec![s("/logentry/formatted").or_else(|| s("/logentry/message")).or_else(|| s("/message"))],
        "platform" => vec![s("/platform")],
        "environment" => vec![s("/environment")],
        "type" => vec![s("/type").or(Some("error".into()))],
        "exception.type" => excs.iter().map(|e| e.get("type").and_then(Value::as_str).map(String::from)).collect(),
        "exception.value" => excs.iter().map(|e| e.get("value").and_then(Value::as_str).map(String::from)).collect(),
        "error.handled" | "error.unhandled" => {
            let unhandled = excs.iter().any(|e| e.pointer("/mechanism/handled") == Some(&Value::Bool(false)));
            vec![Some(if (attr == "error.handled") != unhandled { "true" } else { "false" }.to_string())]
        }
        "user.id" => vec![s("/user/id")],
        "sdk.name" => vec![s("/sdk/name")],
        a => {
            let key = a.trim_start_matches("stacktrace.");
            frames().iter().map(|f| f.get(key).and_then(Value::as_str).map(String::from)).collect()
        }
    };
    out.into_iter().flatten().collect()
}

/// The filters beyond environment and level: all must hold for the issue and event.
fn issue_filters_ok(c: &Connection, filters: &Value, issue_id: i64, event_row: i64, release: Option<&str>) -> rusqlite::Result<bool> {
    let Some(f) = filters.as_object() else { return Ok(true) };
    if f.keys().all(|k| k == "environment" || k == "level") {
        return Ok(true);
    }
    let (first_seen, times_seen, assignee, priority): (i64, i64, Option<i64>, String) = c.query_row(
        &format!("SELECT i.first_seen, i.times_seen, i.assignee_id, {} FROM issues i WHERE i.id = ?", crate::api::issues::DEFAULT_PRIORITY_SQL),
        [issue_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let age_min = (now_s() - first_seen) / 60;
    if let Some(a) = f.get("age") {
        if a.get("older_than_minutes").and_then(Value::as_i64).is_some_and(|m| age_min < m) || a.get("newer_than_minutes").and_then(Value::as_i64).is_some_and(|m| age_min >= m) {
            return Ok(false);
        }
    }
    if f.get("min_events").and_then(Value::as_i64).is_some_and(|n| times_seen < n) {
        return Ok(false);
    }
    match f.get("assigned").and_then(Value::as_str) {
        Some("unassigned") if assignee.is_some() => return Ok(false),
        Some("anyone") if assignee.is_none() => return Ok(false),
        Some(u) if u.starts_with("user:") && assignee.map(|a| a.to_string()).as_deref() != u.strip_prefix("user:") => return Ok(false),
        _ => {}
    }
    if !filter_matches(filters, "priority", Some(&priority)) {
        return Ok(false);
    }
    if f.get("latest_release").and_then(Value::as_bool) == Some(true) {
        let latest: Option<String> = c
            .query_row(
                "SELECT r.version FROM releases r JOIN release_projects rp ON rp.release_id = r.id
                 WHERE rp.project_id = (SELECT project_id FROM issues WHERE id = ?) ORDER BY r.date_created DESC, r.id DESC LIMIT 1",
                [issue_id],
                |r| r.get(0),
            )
            .optional()?;
        if release.is_none() || latest.as_deref() != release {
            return Ok(false);
        }
    }
    if let Some(tags) = f.get("tags").and_then(Value::as_array) {
        let ev_tags: Value = c
            .query_row("SELECT tags FROM events WHERE id = ?", [event_row], |r| r.get::<_, String>(0))
            .map(|t| serde_json::from_str(&t).unwrap_or(json!({})))?;
        for m in tags {
            let key = m.get("key").and_then(Value::as_str).unwrap_or("").to_lowercase();
            let vals: Vec<String> = ev_tags
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(k, _)| k.to_lowercase() == key)
                .filter_map(|(_, v)| v.as_str().map(String::from))
                .collect();
            if !match_values(&vals, m.get("match").and_then(Value::as_str).unwrap_or(""), m.get("value").and_then(Value::as_str).unwrap_or("")) {
                return Ok(false);
            }
        }
    }
    if let Some(attrs) = f.get("attributes").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let blob: Vec<u8> = c.query_row("SELECT data FROM events WHERE id = ?", [event_row], |r| r.get(0))?;
        let ev = crate::db::unpack(&blob).unwrap_or(json!({}));
        for m in attrs {
            let vals = attribute_values(&ev, m.get("attribute").and_then(Value::as_str).unwrap_or(""));
            if !match_values(&vals, m.get("match").and_then(Value::as_str).unwrap_or(""), m.get("value").and_then(Value::as_str).unwrap_or("")) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Sessions in the project over a window (all releases), for "percent of sessions".
fn project_sessions(c: &Connection, project_id: i64, env: Option<&str>, since_ms: i64) -> rusqlite::Result<i64> {
    let env = env.unwrap_or("");
    c.query_row(
        "SELECT (SELECT COUNT(*) FROM app_sessions WHERE project_id = ?1 AND (?2 = '' OR environment = ?2) AND started >= ?3)
              + (SELECT COALESCE(SUM(exited + errored + abnormal + unhandled + crashed), 0) FROM session_aggregates
                 WHERE project_id = ?1 AND (?2 = '' OR environment = ?2) AND bucket >= ?3 / 1000)",
        params![project_id, env, since_ms],
        |r| r.get(0),
    )
}

pub fn load_rules(c: &Connection, project_id: i64) -> rusqlite::Result<Vec<Rule>> {
    let mut st = c.prepare("SELECT id, name, conditions, filters, actions, frequency_minutes FROM alert_rules WHERE project_id = ? AND enabled = 1")?;
    st.query_map([project_id], |r| {
        Ok(Rule {
            id: r.get(0)?,
            name: r.get(1)?,
            conditions: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
            filters: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(json!({})),
            actions: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
            frequency_minutes: r.get(5)?,
        })
    })?
    .collect()
}

fn filter_matches(filters: &Value, key: &str, value: Option<&str>) -> bool {
    match filters.get(key).and_then(Value::as_array) {
        None => true,
        Some(list) if list.is_empty() => true,
        Some(list) => value.is_some_and(|v| list.iter().any(|x| x.as_str() == Some(v))),
    }
}

pub const COLOR_NEW: u32 = 0xE5_8A_00;
pub const COLOR_REGRESSION: u32 = 0xD9_3F_0B;
pub const COLOR_CRASH: u32 = 0xC0_0F_0F;
pub const COLOR_FREQUENCY: u32 = 0x7A_3F_D9;

/// One alert to send.
#[derive(Debug, Clone)]
pub struct Alert {
    pub rule_id: i64,
    /// The throttle keys the fire was recorded under (one per condition, joined by U+001F).
    pub key: String,
    pub rule_name: String,
    pub reason: String,
    pub issue_id: i64,
    pub title: String,
    pub description: String,
    pub fields: Vec<(String, String)>,
    pub url: Option<String>,
    pub color: u32,
    pub actions: Vec<Value>,
    /// Structured data for the generic webhook (`data` of its body).
    pub data: Value,
}

/// Throttle: was this rule fired for this key (issue id, or 0 for release-level) recently?
/// Records the fire when not.
fn claim(c: &Connection, rule: &Rule, key: i64, reason: &str) -> rusqlite::Result<bool> {
    let since = now_s() - rule.frequency_minutes * 60;
    let recent: Option<i64> = c
        .query_row(
            "SELECT 1 FROM alert_fires WHERE rule_id = ? AND issue_id = ? AND reason = ? AND fired_at >= ? LIMIT 1",
            params![rule.id, key, reason, since],
            |r| r.get(0),
        )
        .optional()?;
    if recent.is_some() {
        return Ok(false);
    }
    c.execute(
        "INSERT OR IGNORE INTO alert_fires (rule_id, issue_id, fired_at, reason) VALUES (?, ?, ?, ?)",
        params![rule.id, key, now_s(), reason],
    )?;
    Ok(true)
}

/// Decides which alerts the processed envelope triggers (pure database work).
pub fn evaluate(c: &Connection, app_url: Option<&str>, project: &ProjectRow, report: &Report) -> rusqlite::Result<Vec<Alert>> {
    let rules = load_rules(c, project.id)?;
    if rules.is_empty() {
        return Ok(Vec::new());
    }
    let mut alerts = Vec::new();
    for ev in &report.events {
        if ev.outcome.duplicate {
            continue;
        }
        let o = &ev.outcome;
        let (env, release, users, count, short): (Option<String>, Option<String>, i64, i64, i64) = c.query_row(
            "SELECT e.environment, e.release, i.users_seen, i.times_seen, i.short_id FROM events e JOIN issues i ON i.id = e.issue_id WHERE e.id = ?",
            [o.event_row_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        for rule in &rules {
            if !filter_matches(&rule.filters, "environment", env.as_deref())
                || !filter_matches(&rule.filters, "level", Some(&o.level))
                || !issue_filters_ok(c, &rule.filters, o.issue_id, o.event_row_id, release.as_deref())?
            {
                continue;
            }
            // A rule acts once per event, however many of its conditions match, as Sentry's
            // rule processor runs a rule's actions once (src/sentry/rules/processing/processor.py,
            // `activate_downstream_actions`). Each condition is still throttled on its own.
            let mut fired: Vec<(&str, String, u32)> = Vec::new();
            for cond in &rule.conditions {
                let ty = cond.get("type").and_then(Value::as_str).unwrap_or("");
                let (fires, reason, color) = match ty {
                    "new_issue" => (o.is_new_issue, "New issue".to_string(), COLOR_NEW),
                    "regression" => (o.is_regression || o.unignored, if o.unignored { "Escalating".to_string() } else { "Regression".to_string() }, COLOR_REGRESSION),
                    // Archived (ignored) and back past its condition (Sentry's escalating).
                    "escalating" => (o.unignored, "Escalating".to_string(), COLOR_REGRESSION),
                    "users" => {
                        let n = cond.get("count").and_then(Value::as_i64).unwrap_or(i64::MAX);
                        let w = cond.get("window_minutes").and_then(Value::as_i64).unwrap_or(60);
                        let seen: i64 = c.query_row(
                            "SELECT COUNT(DISTINCT user_key) FROM events WHERE issue_id = ? AND timestamp >= ? AND user_key IS NOT NULL",
                            params![o.issue_id, now_ms() - w * 60_000],
                            |r| r.get(0),
                        )?;
                        (seen > n, format!("{seen} players in {w} min"), COLOR_FREQUENCY)
                    }
                    // Sentry's EventFrequencyPercentCondition: the last hour's sessions (at least
                    // 50) scaled to the interval, against the issue's events in it.
                    "percent_sessions" => {
                        let pct = cond.get("percent").and_then(Value::as_f64).unwrap_or(100.0);
                        let w = cond.get("window_minutes").and_then(Value::as_i64).unwrap_or(60).clamp(1, 60);
                        let hour = project_sessions(c, project.id, env.as_deref(), now_ms() - 3_600_000)?;
                        let events: i64 = c.query_row(
                            "SELECT COUNT(*) FROM events WHERE issue_id = ? AND timestamp >= ?",
                            params![o.issue_id, now_ms() - w * 60_000],
                            |r| r.get(0),
                        )?;
                        let per_window = hour as f64 / (60.0 / w as f64);
                        let share = if hour >= 50 && per_window > 0.0 { 100.0 * events as f64 / per_window } else { 0.0 };
                        (share > pct, format!("{share:.1}% of sessions in {w} min"), COLOR_FREQUENCY)
                    }
                    "fatal" => (ev.is_crash || o.level == "fatal", "Crash".to_string(), COLOR_CRASH),
                    "frequency" => {
                        let n = cond.get("count").and_then(Value::as_i64).unwrap_or(i64::MAX);
                        let w = cond.get("window_minutes").and_then(Value::as_i64).unwrap_or(60);
                        let since_hour = (now_s() - w * 60) / 3600 * 3600;
                        let seen: i64 = c.query_row(
                            "SELECT COALESCE(SUM(events), 0) FROM issue_hourly WHERE issue_id = ? AND hour >= ?",
                            params![o.issue_id, since_hour],
                            |r| r.get(0),
                        )?;
                        (seen > n, format!("{seen} events in {w} min"), COLOR_FREQUENCY)
                    }
                    _ => (false, String::new(), 0),
                };
                if fires && claim(c, rule, o.issue_id, ty)? {
                    fired.push((ty, reason, color));
                }
            }
            if fired.is_empty() {
                continue;
            }
            // The most urgent condition leads (crash, then regression, new issue, frequency).
            let rank = |ty: &str| ["fatal", "regression", "escalating", "new_issue", "percent_sessions", "users", "frequency"].iter().position(|t| *t == ty).unwrap_or(9);
            fired.sort_by_key(|(ty, _, _)| rank(ty));
            let reason = fired.iter().map(|(_, r, _)| r.as_str()).collect::<Vec<_>>().join(" · ");
            let color = fired[0].2;
            let conditions: Vec<&str> = fired.iter().map(|(t, _, _)| *t).collect();
            let mut fields = vec![("Count".to_string(), count.to_string()), ("Users".to_string(), users.to_string())];
            if let Some(e) = &env {
                fields.push(("Environment".into(), e.clone()));
            }
            if let Some(r) = &release {
                fields.push(("Release".into(), r.clone()));
            }
            let culprit: Option<String> = c.query_row("SELECT culprit FROM issues WHERE id = ?", [o.issue_id], |r| r.get(0))?;
            let short_id = crate::api::search::short_id(&project.slug, short);
            let web = app_url.map(|u| format!("{u}/{}/{}/issues/{}", project.org_slug, project.slug, o.issue_id));
            let data = json!({
                "event": {
                    "event_id": ev.event_id,
                    "title": ev.title,
                    "culprit": culprit,
                    "level": o.level,
                    "environment": env,
                    "release": release,
                    "issue_id": o.issue_id.to_string(),
                    "short_id": short_id,
                    "is_crash": ev.is_crash,
                    "count": count,
                    "user_count": users,
                    "project": project.slug,
                    "organization": project.org_slug,
                    "web_url": web.as_ref().map(|w| format!("{w}?event={}", ev.event_id)),
                    "issue_url": web,
                    "url": app_url.map(|u| format!("{u}/api/0/projects/{}/{}/events/{}/", project.org_slug, project.slug, ev.event_id)),
                },
                "triggered_rule": rule.name,
                "reason": reason,
                "conditions": conditions,
            });
            alerts.push(Alert {
                rule_id: rule.id,
                key: conditions.join("\u{1f}"),
                rule_name: rule.name.clone(),
                reason,
                issue_id: o.issue_id,
                title: format!("{short_id}: {}", ev.title),
                description: culprit.unwrap_or_default(),
                fields,
                url: web,
                color,
                data,
                actions: rule.actions.clone(),
            });
        }
    }
    // Metric conditions, on new data too (not only on the minute tick).
    if report.sessions > 0 || !report.events.is_empty() {
        alerts.extend(evaluate_metrics(c, app_url, project, &rules)?);
    }
    Ok(alerts)
}

pub const COLOR_RESOLVED: u32 = 0x2E_9E_5B;

/// Metric conditions over the whole project: each (rule, condition, release/environment) is a
/// state that alerts when it starts breaching and again when it recovers. With too little data
/// (`min_sessions`) the state is left as it is.
pub fn evaluate_metrics(c: &Connection, app_url: Option<&str>, project: &ProjectRow, rules: &[Rule]) -> rusqlite::Result<Vec<Alert>> {
    let mut alerts = Vec::new();
    let releases_url = |release: &str| app_url.map(|u| format!("{u}/{}/{}/releases/{}", project.org_slug, project.slug, encode_path(release)));
    let issues_url = app_url.map(|u| format!("{u}/{}/{}/issues", project.org_slug, project.slug));
    for rule in rules {
        for cond in &rule.conditions {
            let ty = cond.get("type").and_then(Value::as_str).unwrap_or("");
            let window = cond.get("window_minutes").and_then(Value::as_i64).unwrap_or(60);
            let since = now_ms() - window * 60_000;
            // (state key, breaching?, value, title, description, fields, url, metric name, release, env)
            let mut checks: Vec<(String, Option<bool>, f64, String, String, Vec<(String, String)>, Option<String>, &str, Option<String>, Option<String>)> = Vec::new();
            match ty {
                "crash_free_drop" | "crash_free_users_drop" => {
                    let users = ty == "crash_free_users_drop";
                    let threshold = cond.get("threshold").and_then(Value::as_f64).unwrap_or(99.0);
                    let min = cond.get("min_sessions").and_then(Value::as_i64).unwrap_or(20);
                    // Releases with sessions in the window, and any this condition is firing for.
                    let prefix = format!("{ty}:");
                    let mut pairs: Vec<(String, String)> = {
                        let mut st = c.prepare("SELECT DISTINCT release, environment FROM app_sessions WHERE project_id = ? AND updated >= ?")?;
                        st.query_map(params![project.id, since], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
                    };
                    let mut st = c.prepare("SELECT key FROM alert_metric_state WHERE rule_id = ? AND firing = 1 AND key LIKE ? || '%'")?;
                    for k in st.query_map(params![rule.id, prefix], |r| r.get::<_, String>(0))? {
                        let k = k?;
                        if let Some((rel, env)) = k[prefix.len()..].rsplit_once('\u{1f}') {
                            pairs.push((rel.to_string(), env.to_string()));
                        }
                    }
                    pairs.sort();
                    pairs.dedup();
                    for (release, env) in pairs {
                        if !filter_matches(&rule.filters, "environment", Some(&env)) {
                            continue;
                        }
                        let h = release_health(c, project.id, &release, Some(&env), since)?;
                        let (rate, label) = if users { (h.crash_free_users, "crash-free players") } else { (h.crash_free_sessions, "crash-free sessions") };
                        let enough = h.sessions >= min && rate.is_some();
                        let rate = rate.unwrap_or(100.0);
                        let other = if users { h.crash_free_sessions } else { h.crash_free_users };
                        checks.push((
                            format!("{prefix}{release}\u{1f}{env}"),
                            enough.then_some(rate < threshold),
                            rate,
                            format!("{release}: {rate:.2}% {label} ({env})"),
                            if users {
                                format!("{} of {} players crashed in the last {window} min (threshold {threshold}%).", h.crashed_users, h.users)
                            } else {
                                format!("{} of {} sessions crashed in the last {window} min (threshold {threshold}%).", h.crashed, h.sessions)
                            },
                            vec![
                                (if users { "Crash-free sessions" } else { "Crash-free users" }.into(), other.map(|u| format!("{u:.2}%")).unwrap_or_else(|| "-".into())),
                                ("Release".into(), release.clone()),
                                ("Environment".into(), env.clone()),
                            ],
                            releases_url(&release),
                            if users { "crash_free_users" } else { "crash_free_sessions" },
                            Some(release),
                            Some(env),
                        ));
                    }
                }
                "error_count" | "user_count" => {
                    let n = cond.get("count").and_then(Value::as_i64).unwrap_or(i64::MAX);
                    let envs: Vec<String> = rule.filters.get("environment").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
                    let levels: Vec<String> = rule.filters.get("level").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
                    let what = if ty == "error_count" { "COUNT(*)" } else { "COUNT(DISTINCT user_key)" };
                    let value: i64 = c.query_row(
                        &format!(
                            "SELECT {what} FROM events WHERE project_id = ? AND timestamp >= ?
                             AND (? = '[]' OR environment IN (SELECT value FROM json_each(?)))
                             AND (? = '[]' OR level IN (SELECT value FROM json_each(?)))"
                        ),
                        params![project.id, since, json!(envs).to_string(), json!(envs).to_string(), json!(levels).to_string(), json!(levels).to_string()],
                        |r| r.get(0),
                    )?;
                    let noun = if ty == "error_count" { "errors" } else { "players with errors" };
                    let scope = if envs.is_empty() { String::new() } else { format!(" ({})", envs.join(", ")) };
                    checks.push((
                        ty.to_string(),
                        // More than the threshold, as Sentry compares (value > comparison).
                        Some(value > n),
                        value as f64,
                        format!("{}: {value} {noun} in {window} min{scope}", project.name),
                        format!("Threshold: {n} {noun} in {window} min."),
                        vec![("Threshold".into(), n.to_string()), ("Window".into(), format!("{window} min"))],
                        issues_url.clone(),
                        if ty == "error_count" { "count" } else { "count_unique(user)" },
                        None,
                        envs.first().cloned(),
                    ));
                }
                _ => {}
            }
            for (key, breach, value, title, description, fields, url, metric, release, env) in checks {
                let Some(breach) = breach else { continue };
                let was: bool = c
                    .query_row("SELECT firing FROM alert_metric_state WHERE rule_id = ? AND key = ?", params![rule.id, key], |r| r.get(0))
                    .optional()?
                    .unwrap_or(false);
                c.execute(
                    "INSERT INTO alert_metric_state (rule_id, key, firing, value, changed_at) VALUES (?, ?, ?, ?, ?)
                     ON CONFLICT (rule_id, key) DO UPDATE SET value = excluded.value,
                       changed_at = CASE WHEN firing != excluded.firing THEN excluded.changed_at ELSE changed_at END, firing = excluded.firing",
                    params![rule.id, key, breach, value, now_s()],
                )?;
                if breach == was {
                    continue;
                }
                let status = if breach { "critical" } else { "resolved" };
                let reason = match (ty, breach) {
                    ("crash_free_drop", true) => "Crash-free sessions dropped",
                    ("crash_free_users_drop", true) => "Crash-free players dropped",
                    ("error_count", true) => "Error count over threshold",
                    ("user_count", true) => "Players with errors over threshold",
                    _ => "Resolved",
                };
                alerts.push(Alert {
                    rule_id: rule.id,
                    key: key.clone(),
                    rule_name: rule.name.clone(),
                    reason: reason.into(),
                    issue_id: 0,
                    title: if breach { title.clone() } else { format!("Resolved: {title}") },
                    description: description.clone(),
                    fields,
                    url: url.clone(),
                    color: if breach { COLOR_CRASH } else { COLOR_RESOLVED },
                    actions: rule.actions.clone(),
                    data: json!({
                        "metric_alert": {
                            "alert_rule": {"id": rule.id.to_string(), "name": rule.name},
                            "status": status,
                            "metric": metric,
                            "condition": cond,
                            "value": value,
                            "window_minutes": window,
                            "release": release,
                            "environment": env,
                            "project": project.slug,
                            "organization": project.org_slug,
                            "key": key,
                        },
                        "description_title": title,
                        "description_text": description,
                        "web_url": url,
                    }),
                });
            }
        }
    }
    Ok(alerts)
}

/// The minute tick: metric conditions of every project, so a metric alert also resolves when
/// no new data arrives.
pub async fn check_metrics(app: &App) -> anyhow::Result<usize> {
    let url = app.config.public_url.clone();
    let alerts = app
        .db
        .call(move |c| {
            let ids: Vec<i64> = {
                let mut st = c.prepare(
                    "SELECT DISTINCT project_id FROM alert_rules WHERE enabled = 1 AND (conditions LIKE '%crash_free%' OR conditions LIKE '%error_count%' OR conditions LIKE '%user_count%')",
                )?;
                st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
            };
            let mut out = Vec::new();
            for id in ids {
                if let Some(p) = crate::db::project_by_id(c, id)? {
                    let rules = load_rules(c, id)?;
                    out.extend(evaluate_metrics(c, url.as_deref(), &p, &rules)?);
                }
            }
            Ok(out)
        })
        .await?;
    let n = alerts.len();
    for a in alerts {
        deliver(app, &a, false).await?;
    }
    Ok(n)
}

/// Percent-encodes a path segment (release names carry `@`, `+` and spaces).
fn encode_path(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Sends an alert to each of its actions and records every delivery. Returns how many succeeded.
pub async fn deliver(app: &App, a: &Alert, test: bool) -> anyhow::Result<Vec<(Value, crate::notify::Delivery)>> {
    let mut out = Vec::new();
    for action in &a.actions {
        let channel = action.get("type").and_then(Value::as_str).unwrap_or("?").to_string();
        let d = if channel == "email" {
            let to: Vec<String> = action.get("to").and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
            crate::mail::send(app.config.smtp.as_ref(), &to, a).await
        } else {
            match crate::notify::build(action, a) {
                Ok(req) => crate::notify::send(&app.processor.http, &req).await,
                Err(e) => crate::notify::Delivery { status: None, error: Some(e), attempts: 0, duration_ms: 0 },
            }
        };
        match &d.error {
            None => tracing::info!(rule = a.rule_id, channel, "alert delivered: {}", a.title),
            Some(e) => tracing::warn!(rule = a.rule_id, channel, "alert delivery failed: {e}"),
        }
        let (rid, target, title, d2) = (a.rule_id, crate::notify::target(action), a.title.clone(), d.clone());
        app.db
            .call(move |c| {
                c.execute(
                    "INSERT INTO alert_deliveries (rule_id, channel, target, title, status, error, attempts, duration_ms, test, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![rid, channel, target, title, d2.status, d2.error, d2.attempts, d2.duration_ms, test as i64, now_s()],
                )?;
                // Keep the last 50 per rule.
                c.execute(
                    "DELETE FROM alert_deliveries WHERE rule_id = ?1 AND id NOT IN (SELECT id FROM alert_deliveries WHERE rule_id = ?1 ORDER BY id DESC LIMIT 50)",
                    [rid],
                )?;
                Ok(())
            })
            .await?;
        out.push((action.clone(), d));
    }
    Ok(out)
}

pub async fn on_report(app: &App, project: &ProjectRow, report: &Report) -> anyhow::Result<()> {
    if report.events.is_empty() && report.sessions == 0 {
        return Ok(());
    }
    let p = project.clone();
    let r = report.clone();
    let url = app.config.public_url.clone();
    let alerts = app.db.call(move |c| Ok(evaluate(c, url.as_deref(), &p, &r)?)).await?;
    for a in alerts {
        let results = deliver(app, &a, false).await?;
        if results.iter().any(|(_, d)| d.ok()) {
            let (rid, iid, keys) = (a.rule_id, a.issue_id, a.key.clone());
            app.db
                .call(move |c| {
                    for key in keys.split('\u{1f}') {
                        c.execute(
                            "UPDATE alert_fires SET delivered = 1 WHERE rule_id = ?1 AND issue_id = ?2 AND reason = ?3
                             AND fired_at = (SELECT MAX(fired_at) FROM alert_fires WHERE rule_id = ?1 AND issue_id = ?2 AND reason = ?3)",
                            params![rid, iid, key],
                        )?;
                    }
                    Ok(())
                })
                .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_rules() {
        let ok = json!({"name": "x", "conditions": [{"type": "fatal"}, {"type": "frequency", "count": 5, "window_minutes": 10}],
                        "actions": [{"type": "discord", "webhook_url": "https://discord.com/api/webhooks/1/abc"}]});
        assert!(validate(&ok).is_ok());
        assert!(validate(&json!({"name": "x", "conditions": [{"type": "nope"}], "actions": []})).is_err());
        assert!(validate(&json!({"name": "x", "conditions": [{"type": "fatal"}], "actions": [{"type": "discord", "webhook_url": "ftp://x"}]})).is_err());
    }

    #[test]
    fn payload_shape() {
        let a = Alert { rule_id: 1, key: "k".into(), rule_name: "r".into(), reason: "Crash".into(), issue_id: 2, title: "T".into(), description: "d".into(),
                        fields: vec![("Users".into(), "3".into())], url: None, color: 1, actions: vec![], data: json!({}) };
        let p = crate::notify::discord(&a);
        assert_eq!(p["embeds"][0]["fields"][0]["value"], "3");
        assert_eq!(p["allowed_mentions"]["parse"], json!([]));
    }

    #[test]
    fn release_paths_are_encoded() {
        assert_eq!(encode_path("My Game@1.2.3+build.7"), "My%20Game%401.2.3%2Bbuild.7");
    }

    #[test]
    fn filters() {
        let f = json!({"environment": ["demo"]});
        assert!(filter_matches(&f, "environment", Some("demo")));
        assert!(!filter_matches(&f, "environment", Some("playtest")));
        assert!(filter_matches(&f, "level", Some("error")));
    }
}
