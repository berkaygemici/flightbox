//! Email alerts over SMTP. One message per recipient, plain text and HTML, like Sentry's issue
//! alert mail (src/sentry/templates/sentry/emails/error.txt / error.html): what happened, where,
//! the facts, and a link to the issue. The server comes from `FLIGHTBOX_SMTP_URL`.

use std::time::{Duration, Instant};

use lettre::message::{Mailbox, MultiPart};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::alerts::Alert;
use crate::app::SmtpConfig;
use crate::notify::Delivery;

pub const MAX_RECIPIENTS: usize = 20;

/// A plausible single address: one `@`, no spaces or line breaks, a dot in the domain.
pub fn valid_address(a: &str) -> bool {
    let Some((local, domain)) = a.split_once('@') else { return false };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !a.contains(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == ',' || c == ';')
        && a.matches('@').count() == 1
        && a.len() <= 254
}

pub struct Rendered {
    pub subject: String,
    pub text: String,
    pub html: String,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The message for an alert. Pure, so it is unit tested.
pub fn render(a: &Alert) -> Rendered {
    let short = a.data.pointer("/event/short_id").and_then(|v| v.as_str());
    let subject = match short {
        // Issue alert titles already start with "GAME-7: ".
        Some(s) => format!("[flightbox] {s} - {}", a.title.strip_prefix(&format!("{s}: ")).unwrap_or(&a.title)),
        None => format!("[flightbox] {}", a.title),
    };
    let subject: String = subject.replace(['\r', '\n'], " ").chars().take(200).collect();

    let mut text = format!("{}\n\n{}\n", a.reason, a.title);
    if !a.description.is_empty() {
        text += &format!("{}\n", a.description);
    }
    text.push('\n');
    for (k, v) in &a.fields {
        text += &format!("{k}: {v}\n");
    }
    if let Some(u) = &a.url {
        text += &format!("\nOpen it: {u}\n");
    }
    text += &format!("\nRule: {}\n", a.rule_name);

    let color = format!("#{:06X}", a.color);
    let rows: String = a
        .fields
        .iter()
        .map(|(k, v)| format!(r#"<tr><td style="padding:6px 16px 6px 0;color:#71717a;white-space:nowrap;vertical-align:top">{}</td><td style="padding:6px 0;color:#18181b">{}</td></tr>"#, esc(k), esc(v)))
        .collect();
    let button = a
        .url
        .as_ref()
        .map(|u| format!(r#"<p style="margin:24px 0 0"><a href="{}" style="display:inline-block;padding:10px 16px;border-radius:8px;background:#18181b;color:#ffffff;text-decoration:none;font-weight:600">Open the issue</a></p>"#, esc(u)))
        .unwrap_or_default();
    let html = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"></head><body style="margin:0;padding:24px;background:#f4f4f5;font-family:-apple-system,Segoe UI,Helvetica,Arial,sans-serif;font-size:14px;line-height:1.5">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr><td align="center">
<table role="presentation" width="600" cellpadding="0" cellspacing="0" style="max-width:600px;background:#ffffff;border-radius:12px;border-top:4px solid {color}">
<tr><td style="padding:24px 28px">
<p style="margin:0 0 8px;color:{color};font-weight:600;font-size:12px;text-transform:uppercase;letter-spacing:.04em">{reason}</p>
<h1 style="margin:0 0 6px;font-size:18px;color:#18181b">{title}</h1>
<p style="margin:0 0 18px;color:#52525b;font-family:SFMono-Regular,Menlo,Consolas,monospace;font-size:12.5px">{desc}</p>
<table role="presentation" cellpadding="0" cellspacing="0" style="font-size:13px">{rows}</table>
{button}
<p style="margin:28px 0 0;color:#a1a1aa;font-size:12px">Sent by flightbox for the alert rule “{rule}”.</p>
</td></tr></table></td></tr></table></body></html>"#,
        reason = esc(&a.reason),
        title = esc(&a.title),
        desc = esc(&a.description),
        rule = esc(&a.rule_name),
    );
    Rendered { subject, text, html }
}

/// Sends the alert to each address: up to two tries each when the server answers with a
/// temporary failure.
pub async fn send(cfg: Option<&SmtpConfig>, to: &[String], a: &Alert) -> Delivery {
    let start = Instant::now();
    let done = |error: Option<String>, attempts: u32| Delivery { status: None, error, attempts, duration_ms: start.elapsed().as_millis() as i64 };
    let Some(cfg) = cfg else {
        return done(Some("email is not set up on this server (FLIGHTBOX_SMTP_URL)".into()), 0);
    };
    let transport = match AsyncSmtpTransport::<Tokio1Executor>::from_url(&cfg.url) {
        Ok(b) => b.timeout(Some(Duration::from_secs(15))).build(),
        // Without the URL: it holds the password.
        Err(e) => return done(Some(format!("FLIGHTBOX_SMTP_URL: {e}")), 0),
    };
    let from: Mailbox = match cfg.from.parse() {
        Ok(f) => f,
        Err(e) => return done(Some(format!("FLIGHTBOX_SMTP_FROM: {e}")), 0),
    };
    let r = render(a);
    let mut errors = Vec::new();
    let mut attempts = 0;
    for addr in to {
        let msg = match addr.parse::<Mailbox>().map_err(|e| e.to_string()).and_then(|rcpt| {
            Message::builder()
                .from(from.clone())
                .to(rcpt)
                .subject(&r.subject)
                .multipart(MultiPart::alternative_plain_html(r.text.clone(), r.html.clone()))
                .map_err(|e| e.to_string())
        }) {
            Ok(m) => m,
            Err(e) => {
                errors.push(format!("{addr}: {e}"));
                continue;
            }
        };
        for attempt in 1..=2 {
            attempts += 1;
            match transport.send(msg.clone()).await {
                Ok(_) => break,
                Err(e) if e.is_transient() && attempt == 1 => tokio::time::sleep(Duration::from_secs(2)).await,
                Err(e) => {
                    errors.push(format!("{addr}: {e}"));
                    break;
                }
            }
        }
    }
    done((!errors.is_empty()).then(|| errors.join("; ")), attempts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn alert() -> Alert {
        Alert {
            rule_id: 1,
            key: "k".into(),
            rule_name: "Crashes <now>".into(),
            reason: "New issue".into(),
            issue_id: 7,
            title: "System.NullReferenceException: Object reference not set".into(),
            description: "Inventory in NullRef".into(),
            fields: vec![("Release".into(), "game@1.0".into()), ("Players".into(), "3".into())],
            url: Some("https://crash.example.com/s/g/issues/7?a=1&b=2".into()),
            color: 0xE5303F,
            actions: vec![],
            data: json!({"event": {"short_id": "GAME-7"}}),
        }
    }

    #[test]
    fn renders_text_and_escaped_html() {
        let r = render(&alert());
        assert_eq!(r.subject, "[flightbox] GAME-7 - System.NullReferenceException: Object reference not set");
        assert!(r.text.contains("Release: game@1.0\nPlayers: 3\n"));
        assert!(r.text.contains("Open it: https://crash.example.com/s/g/issues/7?a=1&b=2"));
        assert!(r.html.contains("Crashes &lt;now&gt;"), "rule names are escaped");
        assert!(r.html.contains(r#"href="https://crash.example.com/s/g/issues/7?a=1&amp;b=2""#));
        assert!(r.html.contains("#E5303F"));
    }

    #[test]
    fn short_id_appears_once() {
        let mut a = alert();
        a.title = format!("GAME-7: {}", a.title);
        assert_eq!(render(&a).subject, "[flightbox] GAME-7 - System.NullReferenceException: Object reference not set");
    }

    #[test]
    fn subject_has_no_line_breaks() {
        let mut a = alert();
        a.title = "line one\r\nBcc: someone@example.com".into();
        assert!(!render(&a).subject.contains(['\r', '\n']));
    }

    #[test]
    fn addresses() {
        assert!(valid_address("dev@studio.test"));
        for bad in ["dev", "a@b", "a b@c.d", "a@b.c,d@e.f", "a@@b.c", "a@b.c\nBcc: x@y.z", "<a@b.c>", "a@.b"] {
            assert!(!valid_address(bad), "{bad}");
        }
    }
}
