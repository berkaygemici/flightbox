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
//!     {"type": "crash_free_drop", "threshold": 99.5, "window_minutes": 60, "min_sessions": 50}
//!   ],
//!   "filters": {"environment": ["demo", "production"], "level": ["error", "fatal"]},
//!   "actions": [{"type": "discord", "webhook_url": "https://discord.com/api/webhooks/..."},
//!               {"type": "webhook", "url": "https://example.com/hook", "secret": "..."}],
//!   "frequency_minutes": 30
//! }
//! ```
//!
//! `frequency_minutes` throttles a rule per issue (per release for `crash_free_drop`), like
//! Sentry's "action interval". Conditions mirror Sentry's issue alert conditions
//! (first seen, regression, level, event frequency) and the crash-free rate metric alert.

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
        match c.get("type").and_then(Value::as_str) {
            Some("new_issue" | "regression" | "fatal") => {}
            Some("frequency") => {
                c.get("count").and_then(Value::as_i64).filter(|n| *n > 0).ok_or("frequency needs count > 0")?;
                c.get("window_minutes").and_then(Value::as_i64).filter(|n| (1..=7 * 1440).contains(n)).ok_or("frequency needs window_minutes 1..10080")?;
            }
            Some("crash_free_drop") => {
                c.get("threshold").and_then(Value::as_f64).filter(|t| (0.0..=100.0).contains(t)).ok_or("crash_free_drop needs threshold 0..100")?;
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
    let freq = body.get("frequency_minutes").and_then(Value::as_i64).unwrap_or(30);
    if !(1..=7 * 1440).contains(&freq) {
        return Err("frequency_minutes must be 1..10080".into());
    }
    Ok(json!({
        "name": name, "conditions": conditions, "filters": filters, "actions": actions, "frequency_minutes": freq,
        "enabled": body.get("enabled").and_then(Value::as_bool).unwrap_or(true),
    }))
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
            if !filter_matches(&rule.filters, "environment", env.as_deref()) || !filter_matches(&rule.filters, "level", Some(&o.level)) {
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
                        (seen >= n, format!("{seen} events in {w} min"), COLOR_FREQUENCY)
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
            let rank = |ty: &str| ["fatal", "regression", "new_issue", "frequency"].iter().position(|t| *t == ty).unwrap_or(9);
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
    // Crash-free drop: checked when sessions arrive.
    if report.sessions > 0 {
        let releases: Vec<(String, String)> = {
            let mut st = c.prepare(
                "SELECT DISTINCT release, environment FROM app_sessions WHERE project_id = ? AND updated >= ?",
            )?;
            st.query_map(params![project.id, now_ms() - 3_600_000], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        for rule in &rules {
            for cond in rule.conditions.iter().filter(|c| c.get("type").and_then(Value::as_str) == Some("crash_free_drop")) {
                let threshold = cond.get("threshold").and_then(Value::as_f64).unwrap_or(99.0);
                let window = cond.get("window_minutes").and_then(Value::as_i64).unwrap_or(60);
                let min = cond.get("min_sessions").and_then(Value::as_i64).unwrap_or(20);
                for (release, env) in &releases {
                    if !filter_matches(&rule.filters, "environment", Some(env)) {
                        continue;
                    }
                    let h = release_health(c, project.id, release, Some(env), now_ms() - window * 60_000)?;
                    let Some(rate) = h.crash_free_sessions else { continue };
                    if h.sessions < min || rate >= threshold {
                        continue;
                    }
                    let key = format!("crash_free:{release}:{env}");
                    if !claim(c, rule, 0, &key)? {
                        continue;
                    }
                    alerts.push(Alert {
                        rule_id: rule.id,
                        key,
                        rule_name: rule.name.clone(),
                        reason: "Crash-free sessions dropped".into(),
                        issue_id: 0,
                        title: format!("{release}: {rate:.2}% crash-free sessions ({env})"),
                        description: format!("{} of {} sessions crashed in the last {window} min (threshold {threshold}%).", h.crashed, h.sessions),
                        fields: vec![
                            ("Crash-free users".into(), h.crash_free_users.map(|u| format!("{u:.2}%")).unwrap_or_else(|| "-".into())),
                            ("Release".into(), release.clone()),
                            ("Environment".into(), env.clone()),
                        ],
                        url: app_url.map(|u| format!("{u}/{}/{}/releases/{}", project.org_slug, project.slug, encode_path(release))),
                        color: COLOR_CRASH,
                        actions: rule.actions.clone(),
                        data: json!({
                            "metric_alert": {
                                "alert_rule": {"id": rule.id.to_string(), "name": rule.name},
                                "metric": "crash_free_sessions",
                                "threshold": threshold,
                                "value": rate,
                                "window_minutes": window,
                                "sessions": h.sessions,
                                "crashed": h.crashed,
                                "crash_free_users": h.crash_free_users,
                                "release": release,
                                "environment": env,
                                "project": project.slug,
                                "organization": project.org_slug,
                            },
                            "description_title": format!("{release}: {rate:.2}% crash-free sessions ({env})"),
                            "description_text": format!("{} of {} sessions crashed in the last {window} min (threshold {threshold}%).", h.crashed, h.sessions),
                            "web_url": app_url.map(|u| format!("{u}/{}/{}/releases/{}", project.org_slug, project.slug, encode_path(release))),
                        }),
                    });
                }
            }
        }
    }
    Ok(alerts)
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
