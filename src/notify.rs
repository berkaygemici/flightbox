//! Where alerts go: chat webhooks (Discord, Slack, Microsoft Teams, Google Chat, Mattermost),
//! Telegram, and a signed JSON webhook for your own server.
//!
//! Building a request is pure ([`build`]), so every format is unit tested; [`send`] delivers it
//! with retries and reports what happened for the delivery log.
//!
//! An action in a rule is one of:
//!
//! ```json
//! {"type": "discord",    "webhook_url": "https://discord.com/api/webhooks/…"}
//! {"type": "slack",      "webhook_url": "https://hooks.slack.com/services/…"}
//! {"type": "msteams",    "webhook_url": "https://….logic.azure.com/workflows/…"}
//! {"type": "googlechat", "webhook_url": "https://chat.googleapis.com/v1/spaces/…/messages?key=…"}
//! {"type": "mattermost", "webhook_url": "https://chat.example.com/hooks/…"}
//! {"type": "telegram",   "bot_token": "123:ABC…", "chat_id": "-100…"}
//! {"type": "webhook",    "url": "https://example.com/flightbox", "secret": "…", "headers": {"X-Token": "…"}}
//! {"type": "pagerduty",  "routing_key": "…", "severity": "default"}
//! {"type": "email",      "to": ["oncall@example.com"]}
//! ```
//!
//! Email is not HTTP: [`crate::mail`] sends it.

use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Map, Value, json};
use sha2::Sha256;

use crate::alerts::Alert;

/// Channel ids, in the order the UI offers them.
pub const CHANNELS: &[&str] = &["email", "discord", "slack", "msteams", "googlechat", "mattermost", "telegram", "pagerduty", "webhook"];

const TELEGRAM_API: &str = "https://api.telegram.org";
/// PagerDuty Events API v2 (src/sentry/integrations/pagerduty/client.py).
const PAGERDUTY_API: &str = "https://events.pagerduty.com/v2/enqueue";
const PD_SEVERITIES: [&str; 5] = ["default", "critical", "error", "warning", "info"];

/// Validates one action from the API and returns it normalized. A generic webhook without a
/// secret gets a random one, so its requests can always be verified.
pub fn validate_action(a: &Value) -> Result<Value, String> {
    let ty = a.get("type").and_then(Value::as_str).ok_or("an action needs a type")?;
    let http_url = |key: &str| -> Result<String, String> {
        let url = a.get(key).and_then(Value::as_str).map(str::trim).filter(|u| !u.is_empty()).ok_or(format!("{ty} needs {key}"))?;
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(format!("{key} must be http(s)"));
        }
        Ok(url.to_string())
    };
    match ty {
        "discord" | "slack" | "msteams" | "googlechat" | "mattermost" => Ok(json!({"type": ty, "webhook_url": http_url("webhook_url")?})),
        "telegram" => {
            let token = a.get("bot_token").and_then(Value::as_str).map(str::trim).filter(|t| t.contains(':')).ok_or("telegram needs bot_token (from @BotFather)")?;
            let chat = match a.get("chat_id") {
                Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
                Some(Value::Number(n)) => n.to_string(),
                _ => return Err("telegram needs chat_id".into()),
            };
            Ok(json!({"type": ty, "bot_token": token, "chat_id": chat}))
        }
        "webhook" => {
            let url = http_url("url")?;
            let secret = match a.get("secret").and_then(Value::as_str).map(str::trim) {
                Some(s) if !s.is_empty() => s.to_string(),
                _ => hex::encode(rand::random::<[u8; 24]>()),
            };
            let mut headers = Map::new();
            if let Some(h) = a.get("headers") {
                let obj = h.as_object().ok_or("headers must be an object of strings")?;
                for (k, v) in obj {
                    let v = v.as_str().ok_or("header values must be strings")?;
                    let name_ok = !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
                    if !name_ok || v.contains(['\r', '\n']) {
                        return Err(format!("invalid header {k}"));
                    }
                    if k.eq_ignore_ascii_case("content-type") || k.to_ascii_lowercase().starts_with("sentry-hook-") {
                        return Err(format!("header {k} is set by flightbox"));
                    }
                    headers.insert(k.clone(), Value::String(v.to_string()));
                }
            }
            Ok(json!({"type": ty, "url": url, "secret": secret, "headers": headers}))
        }
        "pagerduty" => {
            // An integration (routing) key of an "Events API v2" integration on a service.
            let key = a.get("routing_key").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if key.len() < 20 || key.len() > 64 || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err("pagerduty needs routing_key, the 32-character integration key of an Events API v2 integration".into());
            }
            let severity = a.get("severity").and_then(Value::as_str).unwrap_or("default");
            if !PD_SEVERITIES.contains(&severity) {
                return Err(format!("severity must be one of {}", PD_SEVERITIES.join(", ")));
            }
            Ok(json!({"type": ty, "routing_key": key, "severity": severity}))
        }
        "email" => {
            let list: Vec<String> = match a.get("to") {
                Some(Value::String(s)) => s.split([',', ';', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
                Some(Value::Array(v)) => v.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
                _ => vec![],
            };
            if list.is_empty() {
                return Err("email needs at least one address in to".into());
            }
            if list.len() > crate::mail::MAX_RECIPIENTS {
                return Err(format!("at most {} addresses", crate::mail::MAX_RECIPIENTS));
            }
            if let Some(bad) = list.iter().find(|x| !crate::mail::valid_address(x)) {
                return Err(format!("not an email address: {bad}"));
            }
            let mut list = list;
            list.sort();
            list.dedup();
            Ok(json!({"type": ty, "to": list}))
        }
        other => Err(format!("unknown action type {other}")),
    }
}

/// Where an action delivers, safe to show and store: the host only, since webhook URLs and
/// Telegram tokens are secrets.
pub fn target(action: &Value) -> String {
    let url = match action.get("type").and_then(Value::as_str) {
        Some("telegram") => return format!("Telegram chat {}", action.get("chat_id").and_then(Value::as_str).unwrap_or("?")),
        // The routing key is a secret; its last four characters tell services apart.
        Some("pagerduty") => {
            let k = action.get("routing_key").and_then(Value::as_str).unwrap_or("");
            return format!("PagerDuty …{}", &k[k.len().saturating_sub(4)..]);
        }
        Some("email") => {
            let to: Vec<&str> = action.get("to").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            return to.join(", ");
        }
        Some("webhook") => action.get("url"),
        _ => action.get("webhook_url"),
    };
    url.and_then(Value::as_str).and_then(|u| u.split("://").nth(1)).and_then(|r| r.split(['/', '?']).next()).unwrap_or("?").to_string()
}

/// One HTTP request to make.
#[derive(Debug, Clone)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

fn json_request(url: &str, body: &Value) -> Request {
    Request { url: url.to_string(), headers: vec![("content-type".into(), "application/json".into())], body: serde_json::to_vec(body).unwrap_or_default() }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
    t.push('…');
    t
}

fn hex_color(c: u32) -> String {
    format!("#{c:06X}")
}

/// Builds the request an action makes for an alert.
pub fn build(action: &Value, a: &Alert) -> Result<Request, String> {
    let ty = action.get("type").and_then(Value::as_str).unwrap_or("");
    let hook = || action.get("webhook_url").and_then(Value::as_str).ok_or_else(|| format!("{ty} has no webhook_url"));
    Ok(match ty {
        "discord" => json_request(hook()?, &discord(a)),
        "slack" => json_request(hook()?, &slack(a)),
        "msteams" => json_request(hook()?, &msteams(a)),
        "googlechat" => json_request(hook()?, &googlechat(a)),
        "mattermost" => json_request(hook()?, &mattermost(a)),
        "telegram" => {
            let token = action.get("bot_token").and_then(Value::as_str).ok_or("telegram has no bot_token")?;
            let chat = action.get("chat_id").and_then(Value::as_str).ok_or("telegram has no chat_id")?;
            let api = std::env::var("FLIGHTBOX_TELEGRAM_API").unwrap_or_else(|_| TELEGRAM_API.to_string());
            json_request(&format!("{api}/bot{token}/sendMessage"), &telegram(a, chat))
        }
        "webhook" => webhook(action, a)?,
        "pagerduty" => {
            let key = action.get("routing_key").and_then(Value::as_str).ok_or("pagerduty has no routing_key")?;
            let sev = action.get("severity").and_then(Value::as_str).unwrap_or("default");
            let api = std::env::var("FLIGHTBOX_PAGERDUTY_API").unwrap_or_else(|_| PAGERDUTY_API.to_string());
            json_request(&api, &pagerduty(a, key, sev))
        }
        "email" => return Err("email is sent over SMTP, not HTTP".into()),
        other => return Err(format!("unknown action type {other}")),
    })
}

/// Discord embed (<https://discord.com/developers/docs/resources/webhook#execute-webhook>).
pub fn discord(a: &Alert) -> Value {
    json!({
        "username": "flightbox",
        "allowed_mentions": {"parse": []},
        "embeds": [{
            "title": truncate(&a.title, 256),
            "url": a.url,
            "description": truncate(&format!("**{}** · {}\n{}", a.reason, a.rule_name, a.description), 4000),
            "color": a.color,
            "fields": a.fields.iter().map(|(k, v)| json!({"name": truncate(k, 256), "value": truncate(v, 1024), "inline": true})).collect::<Vec<_>>(),
            "timestamp": crate::process::normalize::iso_ms(crate::db::now_ms()),
        }]
    })
}

/// Slack's mrkdwn needs `&`, `<` and `>` escaped (<https://api.slack.com/reference/surfaces/formatting#escaping>).
fn slack_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Slack incoming webhook: Block Kit inside a coloured attachment, as Sentry's Slack integration
/// lays out issue alerts (src/sentry/integrations/slack/message_builder/issues.py).
pub fn slack(a: &Alert) -> Value {
    let title = match &a.url {
        Some(u) => format!("*<{}|{}>*", u, slack_escape(&truncate(&a.title, 200))),
        None => format!("*{}*", slack_escape(&truncate(&a.title, 200))),
    };
    let mut blocks = vec![json!({"type": "section", "text": {"type": "mrkdwn", "text": truncate(&format!("{title}\n{}", slack_escape(&a.description)), 3000)}})];
    if !a.fields.is_empty() {
        blocks.push(json!({"type": "section", "fields": a.fields.iter().take(10).map(|(k, v)| json!({"type": "mrkdwn", "text": truncate(&format!("*{}*\n{}", slack_escape(k), slack_escape(v)), 2000)})).collect::<Vec<_>>()}));
    }
    blocks.push(json!({"type": "context", "elements": [{"type": "mrkdwn", "text": format!("*{}* · {} · flightbox", slack_escape(&a.reason), slack_escape(&a.rule_name))}]}));
    if let Some(u) = &a.url {
        blocks.push(json!({"type": "actions", "elements": [{"type": "button", "text": {"type": "plain_text", "text": "Open in flightbox"}, "url": u}]}));
    }
    json!({
        "text": truncate(&format!("{}: {}", a.reason, a.title), 300),
        "attachments": [{"color": hex_color(a.color), "blocks": blocks}],
    })
}

/// Mattermost incoming webhook: Slack-style message attachments, which Mattermost renders
/// (<https://developers.mattermost.com/integrate/reference/message-attachments/>). Block Kit is
/// not supported there.
pub fn mattermost(a: &Alert) -> Value {
    json!({
        "username": "flightbox",
        "attachments": [{
            "fallback": truncate(&format!("{}: {}", a.reason, a.title), 300),
            "color": hex_color(a.color),
            "pretext": format!("**{}** · {}", a.reason, a.rule_name),
            "title": truncate(&a.title, 250),
            "title_link": a.url,
            "text": a.description,
            "fields": a.fields.iter().map(|(k, v)| json!({"title": k, "value": v, "short": true})).collect::<Vec<_>>(),
        }]
    })
}

/// Microsoft Teams Workflows webhook ("When a Teams webhook request is received"): a message
/// with an Adaptive Card attachment
/// (<https://learn.microsoft.com/en-us/microsoftteams/platform/webhooks-and-connectors/how-to/add-incoming-webhook>).
pub fn msteams(a: &Alert) -> Value {
    let urgent = a.color == crate::alerts::COLOR_CRASH;
    let mut body = vec![
        json!({"type": "TextBlock", "text": format!("{} · {}", a.reason, a.rule_name), "size": "Small", "weight": "Bolder", "color": if urgent { "Attention" } else { "Accent" }, "wrap": true}),
        json!({"type": "TextBlock", "text": truncate(&a.title, 400), "size": "Medium", "weight": "Bolder", "wrap": true}),
    ];
    if !a.description.is_empty() {
        body.push(json!({"type": "TextBlock", "text": a.description, "isSubtle": true, "fontType": "Monospace", "wrap": true}));
    }
    if !a.fields.is_empty() {
        body.push(json!({"type": "FactSet", "facts": a.fields.iter().map(|(k, v)| json!({"title": k, "value": v})).collect::<Vec<_>>()}));
    }
    let actions: Vec<Value> = a.url.iter().map(|u| json!({"type": "Action.OpenUrl", "title": "Open in flightbox", "url": u})).collect();
    json!({
        "type": "message",
        "attachments": [{
            "contentType": "application/vnd.microsoft.card.adaptive",
            "contentUrl": null,
            "content": {
                "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                "type": "AdaptiveCard",
                "version": "1.4",
                "msteams": {"width": "Full"},
                "body": body,
                "actions": actions,
            }
        }]
    })
}

/// Google Chat incoming webhook with a card (<https://developers.google.com/workspace/chat/quickstart/webhooks>,
/// card format: <https://developers.google.com/workspace/chat/api/reference/rest/v1/cards>).
pub fn googlechat(a: &Alert) -> Value {
    let html = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut widgets = Vec::new();
    if !a.description.is_empty() {
        widgets.push(json!({"textParagraph": {"text": format!("<code>{}</code>", html(&a.description))}}));
    }
    for (k, v) in &a.fields {
        widgets.push(json!({"decoratedText": {"topLabel": k, "text": html(v)}}));
    }
    if let Some(u) = &a.url {
        widgets.push(json!({"buttonList": {"buttons": [{"text": "Open in flightbox", "onClick": {"openLink": {"url": u}}}]}}));
    }
    json!({
        "text": truncate(&format!("{}: {}", a.reason, a.title), 300),
        "cardsV2": [{
            "cardId": format!("flightbox-{}-{}", a.rule_id, a.issue_id),
            "card": {
                "header": {"title": truncate(&a.title, 200), "subtitle": format!("{} · {}", a.reason, a.rule_name)},
                "sections": [{"widgets": widgets}],
            }
        }]
    })
}

/// Telegram Bot API `sendMessage` with HTML formatting (<https://core.telegram.org/bots/api#sendmessage>).
pub fn telegram(a: &Alert, chat_id: &str) -> Value {
    let h = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut text = format!("<b>{}</b> · {}\n", h(&a.reason), h(&a.rule_name));
    text += &match &a.url {
        Some(u) => format!("<a href=\"{}\">{}</a>\n", h(u), h(&truncate(&a.title, 300))),
        None => format!("<b>{}</b>\n", h(&truncate(&a.title, 300))),
    };
    if !a.description.is_empty() {
        text += &format!("<code>{}</code>\n", h(&truncate(&a.description, 500)));
    }
    for (k, v) in &a.fields {
        text += &format!("\n{}: <b>{}</b>", h(k), h(v));
    }
    json!({"chat_id": chat_id, "text": truncate(&text, 4096), "parse_mode": "HTML", "link_preview_options": {"is_disabled": true}})
}

/// HMAC-SHA256 of the body with the action's secret, hex encoded: the `Sentry-Hook-Signature`
/// Sentry's integration platform sends (src/sentry/sentry_apps/models/servicehook.py
/// `build_signature`), so receivers written for Sentry webhooks verify flightbox's too.
/// A PagerDuty Events API v2 trigger, as Sentry builds it
/// (src/sentry/integrations/pagerduty/client.py, build_pagerduty_event_payload): severity from
/// the event level unless the action fixes one, the issue's short id as `dedup_key` so repeats
/// of one issue land on one incident, and a link back.
pub fn pagerduty(a: &Alert, routing_key: &str, severity: &str) -> Value {
    let ev = a.data.get("event");
    let metric = a.data.get("metric_alert");
    let level = ev.and_then(|e| e.get("level")).and_then(Value::as_str).unwrap_or("error");
    let severity = match severity {
        "default" if metric.is_some() => "critical",
        "default" => match level {
            "debug" | "info" => "info",
            "warning" => "warning",
            "fatal" => "critical",
            _ => "error",
        },
        s => s,
    };
    let project = ev.or(metric).and_then(|e| e.get("project")).and_then(Value::as_str);
    // One incident per issue, and per metric alert state (its trigger and its resolve share it).
    let dedup = match (ev.and_then(|e| e.get("short_id")).and_then(Value::as_str), metric) {
        (Some(s), _) => s.to_string(),
        (None, Some(_)) => format!("flightbox-metric-{}-{}", a.rule_id, a.key.replace('\u{1f}', "/")),
        _ => format!("flightbox-rule-{}-{}", a.rule_id, a.issue_id),
    };
    // A metric alert that recovered resolves its incident (Events API v2 `resolve`).
    if metric.and_then(|m| m.get("status")).and_then(Value::as_str) == Some("resolved") {
        return json!({"routing_key": routing_key, "event_action": "resolve", "dedup_key": dedup});
    }
    let mut details: Map<String, Value> = a.fields.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
    details.insert("rule".into(), Value::String(a.rule_name.clone()));
    details.insert("reason".into(), Value::String(a.reason.clone()));
    if let Some(e) = ev.or(metric) {
        details.insert("data".into(), e.clone());
    }
    let mut body = json!({
        "routing_key": routing_key,
        "event_action": "trigger",
        "dedup_key": dedup,
        "payload": {
            "summary": truncate(&format!("{}: {}", a.reason, a.title), 1024),
            "severity": severity,
            "source": if a.description.is_empty() { "<unknown>".to_string() } else { a.description.clone() },
            "component": project,
            "custom_details": details,
        },
        "client": "flightbox",
    });
    if let Some(u) = &a.url {
        body["client_url"] = json!(u);
        body["links"] = json!([{"href": u, "text": "View the issue in flightbox"}]);
    }
    body
}

pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

/// The generic webhook: Sentry's integration platform envelope (`action`, `installation`, `data`,
/// `actor`; src/sentry/sentry_apps/api/serializers/app_platform_event.py) with its headers, so
/// tools that accept Sentry webhooks accept these. Issue alerts are `event_alert` / `triggered`
/// with `data.event` and `data.triggered_rule`, as in src/sentry/sentry_apps/tasks/sentry_apps.py;
/// crash-free drops are `metric_alert` / `critical`.
pub fn webhook(action: &Value, a: &Alert) -> Result<Request, String> {
    let url = action.get("url").and_then(Value::as_str).ok_or("webhook has no url")?;
    let secret = action.get("secret").and_then(Value::as_str).unwrap_or("");
    let (resource, act) = if a.data.get("metric_alert").is_some() { ("metric_alert", "critical") } else { ("event_alert", "triggered") };
    let body = json!({
        "action": act,
        "installation": {"uuid": format!("flightbox-rule-{}", a.rule_id)},
        "data": a.data,
        "actor": {"type": "application", "id": "flightbox", "name": "flightbox"},
    });
    let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let mut headers = vec![
        ("content-type".to_string(), "application/json".to_string()),
        ("request-id".to_string(), uuid::Uuid::new_v4().simple().to_string()),
        ("sentry-hook-resource".to_string(), resource.to_string()),
        ("sentry-hook-timestamp".to_string(), crate::db::now_s().to_string()),
        ("sentry-hook-signature".to_string(), sign(secret, &bytes)),
    ];
    if let Some(extra) = action.get("headers").and_then(Value::as_object) {
        for (k, v) in extra {
            if let Some(v) = v.as_str() {
                headers.push((k.to_ascii_lowercase(), v.to_string()));
            }
        }
    }
    Ok(Request { url: url.to_string(), headers, body: bytes })
}

/// What happened to one delivery.
#[derive(Debug, Clone)]
pub struct Delivery {
    pub status: Option<u16>,
    pub error: Option<String>,
    pub attempts: u32,
    pub duration_ms: i64,
}

impl Delivery {
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }
}

/// How long to wait before retrying: `Retry-After` in seconds, Discord's `retry_after` in the
/// body, or a short backoff.
fn retry_wait(headers: &reqwest::header::HeaderMap, body: &str, attempt: u32) -> Duration {
    let header = headers.get(reqwest::header::RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<f64>().ok());
    let discord = serde_json::from_str::<Value>(body).ok().and_then(|v| v.get("retry_after").and_then(Value::as_f64));
    let secs = header.or(discord).unwrap_or(if attempt == 1 { 1.0 } else { 4.0 });
    Duration::from_secs_f64(secs.clamp(0.1, 10.0))
}

/// Sends a request: up to three attempts on network errors, 429 and 5xx; 4xx answers are final.
pub async fn send(client: &reqwest::Client, req: &Request) -> Delivery {
    let start = Instant::now();
    let mut attempt = 0;
    loop {
        attempt += 1;
        let mut rb = client.post(&req.url).timeout(Duration::from_secs(10)).body(req.body.clone());
        for (k, v) in &req.headers {
            rb = rb.header(k, v);
        }
        rb = rb.header(reqwest::header::USER_AGENT, concat!("flightbox/", env!("CARGO_PKG_VERSION")));
        let (status, error, wait) = match rb.send().await {
            Ok(resp) => {
                let status = resp.status();
                let headers = resp.headers().clone();
                let body = resp.text().await.unwrap_or_default();
                if status.is_success() {
                    (Some(status.as_u16()), None, None)
                } else {
                    let retry = status.as_u16() == 429 || status.is_server_error();
                    let msg = format!("HTTP {}: {}", status.as_u16(), truncate(body.trim(), 300));
                    (Some(status.as_u16()), Some(msg), retry.then(|| retry_wait(&headers, &body, attempt)))
                }
            }
            // Without the URL: it may carry a token.
            Err(e) => (None, Some(e.without_url().to_string()), Some(retry_wait(&Default::default(), "", attempt))),
        };
        match wait {
            Some(w) if attempt < 3 => tokio::time::sleep(w).await,
            _ => return Delivery { status, error, attempts: attempt, duration_ms: start.elapsed().as_millis() as i64 },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert() -> Alert {
        Alert {
            rule_id: 7,
            key: "fatal".into(),
            rule_name: "Crashes".into(),
            reason: "Crash".into(),
            issue_id: 3,
            title: "MY-GAME-3: EXCEPTION_ACCESS_VIOLATION <x> & y".into(),
            description: "mono_jit_runtime_invoke (mini-runtime.c)".into(),
            fields: vec![("Count".into(), "12".into()), ("Users".into(), "9".into())],
            url: Some("https://crash.example.com/studio/my-game/issues/3".into()),
            color: crate::alerts::COLOR_CRASH,
            actions: vec![],
            data: json!({"event": {"event_id": "abc"}, "triggered_rule": "Crashes"}),
        }
    }

    #[test]
    fn validates_and_normalizes_actions() {
        let w = validate_action(&json!({"type": "webhook", "url": "https://example.com/hook"})).unwrap();
        assert_eq!(w["secret"].as_str().unwrap().len(), 48, "a secret is generated");
        assert_eq!(validate_action(&json!({"type": "webhook", "url": "https://e.com", "secret": "s"})).unwrap()["secret"], "s");
        assert!(validate_action(&json!({"type": "webhook", "url": "https://e.com", "headers": {"X-A": "b\nc"}})).is_err());
        assert!(validate_action(&json!({"type": "webhook", "url": "https://e.com", "headers": {"Sentry-Hook-Signature": "x"}})).is_err());
        assert!(validate_action(&json!({"type": "slack", "webhook_url": "ftp://x"})).is_err());
        assert!(validate_action(&json!({"type": "telegram", "bot_token": "nocolon", "chat_id": "1"})).is_err());
        assert_eq!(validate_action(&json!({"type": "telegram", "bot_token": "1:A", "chat_id": -100})).unwrap()["chat_id"], "-100");
        assert!(validate_action(&json!({"type": "pager"})).is_err());
        for ch in CHANNELS {
            assert!(validate_action(&json!({"type": ch})).is_err(), "{ch} without its settings is refused");
        }
    }

    #[test]
    fn targets_hide_secrets() {
        assert_eq!(target(&json!({"type": "discord", "webhook_url": "https://discord.com/api/webhooks/1/secret"})), "discord.com");
        assert_eq!(target(&json!({"type": "webhook", "url": "http://10.0.0.2:9000/hook?token=x"})), "10.0.0.2:9000");
        assert_eq!(target(&json!({"type": "telegram", "bot_token": "1:secret", "chat_id": "42"})), "Telegram chat 42");
    }

    #[test]
    fn slack_escapes_and_links() {
        let p = slack(&alert());
        let text = p["attachments"][0]["blocks"][0]["text"]["text"].as_str().unwrap();
        assert!(text.starts_with("*<https://crash.example.com/studio/my-game/issues/3|MY-GAME-3: EXCEPTION_ACCESS_VIOLATION &lt;x&gt; &amp; y>*"), "{text}");
        assert_eq!(p["attachments"][0]["color"], "#C00F0F");
        assert_eq!(p["attachments"][0]["blocks"][1]["fields"][0]["text"], "*Count*\n12");
        assert_eq!(p["attachments"][0]["blocks"][3]["elements"][0]["url"], "https://crash.example.com/studio/my-game/issues/3");
    }

    #[test]
    fn teams_card() {
        let p = msteams(&alert());
        let card = &p["attachments"][0];
        assert_eq!(card["contentType"], "application/vnd.microsoft.card.adaptive");
        assert_eq!(card["content"]["type"], "AdaptiveCard");
        assert_eq!(card["content"]["body"][0]["color"], "Attention");
        assert_eq!(card["content"]["body"][3]["facts"][1]["value"], "9");
        assert_eq!(card["content"]["actions"][0]["type"], "Action.OpenUrl");
    }

    #[test]
    fn google_chat_mattermost_telegram() {
        let g = googlechat(&alert());
        assert_eq!(g["cardsV2"][0]["card"]["header"]["subtitle"], "Crash · Crashes");
        assert_eq!(g["cardsV2"][0]["card"]["sections"][0]["widgets"][1]["decoratedText"]["topLabel"], "Count");
        let m = mattermost(&alert());
        assert_eq!(m["attachments"][0]["title_link"], "https://crash.example.com/studio/my-game/issues/3");
        assert_eq!(m["attachments"][0]["fields"][1]["title"], "Users");
        let t = telegram(&alert(), "42");
        assert_eq!(t["parse_mode"], "HTML");
        let text = t["text"].as_str().unwrap();
        assert!(text.contains("&lt;x&gt; &amp; y</a>"), "{text}");
        assert!(text.contains("Count: <b>12</b>"));
        let r = build(&json!({"type": "telegram", "bot_token": "1:A", "chat_id": "42"}), &alert()).unwrap();
        assert_eq!(r.url, "https://api.telegram.org/bot1:A/sendMessage");
    }

    #[test]
    fn webhook_is_signed_like_sentry() {
        let r = build(&json!({"type": "webhook", "url": "https://e.com/h", "secret": "s3cret", "headers": {"X-Token": "t"}}), &alert()).unwrap();
        let h = |k: &str| r.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(h("sentry-hook-resource"), "event_alert");
        assert_eq!(h("sentry-hook-signature"), sign("s3cret", &r.body));
        assert_eq!(h("x-token"), "t");
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(body["action"], "triggered");
        assert_eq!(body["data"]["triggered_rule"], "Crashes");
        assert_eq!(body["actor"]["id"], "flightbox");
        // Known answer: HMAC-SHA256("key", "The quick brown fox jumps over the lazy dog") (RFC 4231 style vector from Wikipedia).
        assert_eq!(sign("key", b"The quick brown fox jumps over the lazy dog"), "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8");
    }

    #[test]
    fn long_text_is_cut_by_characters() {
        assert_eq!(truncate("ğüşiöç", 4), "ğüş…");
        assert_eq!(truncate("abc", 3), "abc");
    }
}
