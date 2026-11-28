//! Alert rules and Discord delivery.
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
//!   "actions": [{"type": "discord", "webhook_url": "https://discord.com/api/webhooks/..."}],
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
    for a in actions {
        match a.get("type").and_then(Value::as_str) {
            Some("discord") => {
                let url = a.get("webhook_url").and_then(Value::as_str).ok_or("discord needs webhook_url")?;
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    return Err("webhook_url must be http(s)".into());
                }
            }
            _ => return Err(format!("unknown action {a}")),
        }
    }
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

/// One alert to send.
#[derive(Debug, Clone)]
pub struct Alert {
    pub rule_id: i64,
    /// The throttle key the fire was recorded under.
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
            for cond in &rule.conditions {
                let ty = cond.get("type").and_then(Value::as_str).unwrap_or("");
                let (fires, reason, color) = match ty {
                    "new_issue" => (o.is_new_issue, "New issue".to_string(), 0xE5_8A_00),
                    "regression" => (o.is_regression || o.unignored, if o.unignored { "Escalating".to_string() } else { "Regression".to_string() }, 0xD9_3F_0B),
                    "fatal" => (ev.is_crash || o.level == "fatal", "Crash".to_string(), 0xC0_0F_0F),
                    "frequency" => {
                        let n = cond.get("count").and_then(Value::as_i64).unwrap_or(i64::MAX);
                        let w = cond.get("window_minutes").and_then(Value::as_i64).unwrap_or(60);
                        let since_hour = (now_s() - w * 60) / 3600 * 3600;
                        let seen: i64 = c.query_row(
                            "SELECT COALESCE(SUM(events), 0) FROM issue_hourly WHERE issue_id = ? AND hour >= ?",
                            params![o.issue_id, since_hour],
                            |r| r.get(0),
                        )?;
                        (seen >= n, format!("{seen} events in {w} min"), 0x7A_3F_D9)
                    }
                    _ => (false, String::new(), 0),
                };
                if !fires {
                    continue;
                }
                let key = if ty == "frequency" { "frequency" } else { ty };
                if !claim(c, rule, o.issue_id, key)? {
                    continue;
                }
                let mut fields = vec![("Count".to_string(), count.to_string()), ("Users".to_string(), users.to_string())];
                if let Some(e) = &env {
                    fields.push(("Environment".into(), e.clone()));
                }
                if let Some(r) = &release {
                    fields.push(("Release".into(), r.clone()));
                }
                let culprit: Option<String> = c.query_row("SELECT culprit FROM issues WHERE id = ?", [o.issue_id], |r| r.get(0))?;
                alerts.push(Alert {
                    rule_id: rule.id,
                    key: key.to_string(),
                    rule_name: rule.name.clone(),
                    reason,
                    issue_id: o.issue_id,
                    title: format!("{}: {}", crate::api::search::short_id(&project.slug, short), ev.title),
                    description: culprit.unwrap_or_default(),
                    fields,
                    url: app_url.map(|u| format!("{u}/organizations/{}/issues/{}/", project.org_slug, o.issue_id)),
                    color,
                    actions: rule.actions.clone(),
                });
            }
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
                        url: None,
                        color: 0xC0_0F_0F,
                        actions: rule.actions.clone(),
                    });
                }
            }
        }
    }
    Ok(alerts)
}

/// Discord webhook payload (<https://discord.com/developers/docs/resources/webhook#execute-webhook>).
pub fn discord_payload(a: &Alert) -> Value {
    let truncate = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    json!({
        "username": "flightbox",
        "allowed_mentions": {"parse": []},
        "embeds": [{
            "title": truncate(&a.title, 256),
            "url": a.url,
            "description": truncate(&format!("**{}** · {}\n{}", a.reason, a.rule_name, a.description), 4000),
            "color": a.color,
            "fields": a.fields.iter().map(|(k, v)| json!({"name": truncate(k, 256), "value": truncate(v, 1024), "inline": true})).collect::<Vec<_>>(),
            "timestamp": crate::process::normalize::iso_ms(now_ms()),
        }]
    })
}

pub async fn deliver(client: &reqwest::Client, a: &Alert) -> anyhow::Result<()> {
    for action in &a.actions {
        if action.get("type").and_then(Value::as_str) != Some("discord") {
            continue;
        }
        let Some(url) = action.get("webhook_url").and_then(Value::as_str) else { continue };
        let payload = discord_payload(a);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let resp = client.post(url).json(&payload).timeout(std::time::Duration::from_secs(10)).send().await?;
            if resp.status().as_u16() == 429 && attempt < 3 {
                // Discord says how long to wait.
                let wait = resp.json::<Value>().await.ok().and_then(|v| v.get("retry_after").and_then(Value::as_f64)).unwrap_or(1.0);
                tokio::time::sleep(std::time::Duration::from_secs_f64(wait.min(10.0))).await;
                continue;
            }
            resp.error_for_status()?;
            break;
        }
    }
    Ok(())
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
        match deliver(&app.processor.http, &a).await {
            Ok(()) => {
                tracing::info!(rule = a.rule_id, issue = a.issue_id, "alert sent: {} ({})", a.title, a.reason);
                let (rid, iid, key) = (a.rule_id, a.issue_id, a.key.clone());
                app.db
                    .call(move |c| {
                        Ok(c.execute(
                            "UPDATE alert_fires SET delivered = 1 WHERE rule_id = ?1 AND issue_id = ?2 AND reason = ?3
                             AND fired_at = (SELECT MAX(fired_at) FROM alert_fires WHERE rule_id = ?1 AND issue_id = ?2 AND reason = ?3)",
                            params![rid, iid, key],
                        )?)
                    })
                    .await?;
            }
            Err(e) => tracing::warn!(rule = a.rule_id, "alert delivery failed: {e:#}"),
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
                        fields: vec![("Users".into(), "3".into())], url: None, color: 1, actions: vec![] };
        let p = discord_payload(&a);
        assert_eq!(p["embeds"][0]["fields"][0]["value"], "3");
        assert_eq!(p["allowed_mentions"]["parse"], json!([]));
    }

    #[test]
    fn filters() {
        let f = json!({"environment": ["demo"]});
        assert!(filter_matches(&f, "environment", Some("demo")));
        assert!(!filter_matches(&f, "environment", Some("playtest")));
        assert!(filter_matches(&f, "level", Some("error")));
    }
}
