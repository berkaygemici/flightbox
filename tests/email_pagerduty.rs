//! Email over real SMTP (lettre against a small SMTP server) and PagerDuty's Events API v2,
//! fired by a real Unity event.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::http::StatusCode;
use common::{TestApp, fresh_fixture};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Default, Debug, Clone)]
struct Mail {
    from: String,
    to: Vec<String>,
    data: String,
}
type Mailbox = Arc<Mutex<Vec<Mail>>>;

/// Enough SMTP (RFC 5321) to take mail: EHLO, MAIL, RCPT, DATA, QUIT.
async fn smtp_sink() -> (u16, Mailbox) {
    let box_: Mailbox = Arc::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let b2 = box_.clone();
    tokio::spawn(async move {
        loop {
            let (sock, _) = listener.accept().await.unwrap();
            let b = b2.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut r = BufReader::new(r);
                w.write_all(b"220 sink ESMTP\r\n").await.unwrap();
                let mut cur = Mail::default();
                let mut line = String::new();
                loop {
                    line.clear();
                    if r.read_line(&mut line).await.unwrap() == 0 {
                        return;
                    }
                    let up = line.to_ascii_uppercase();
                    if up.starts_with("EHLO") || up.starts_with("HELO") {
                        w.write_all(b"250-sink\r\n250 8BITMIME\r\n").await.unwrap();
                    } else if up.starts_with("MAIL FROM:") {
                        cur = Mail { from: line[10..].trim().to_string(), ..Default::default() };
                        w.write_all(b"250 OK\r\n").await.unwrap();
                    } else if up.starts_with("RCPT TO:") {
                        cur.to.push(line[8..].trim().to_string());
                        w.write_all(b"250 OK\r\n").await.unwrap();
                    } else if up.starts_with("DATA") {
                        w.write_all(b"354 go\r\n").await.unwrap();
                        loop {
                            line.clear();
                            r.read_line(&mut line).await.unwrap();
                            if line == ".\r\n" {
                                break;
                            }
                            cur.data.push_str(&line);
                        }
                        b.lock().unwrap().push(cur.clone());
                        w.write_all(b"250 queued\r\n").await.unwrap();
                    } else if up.starts_with("QUIT") {
                        w.write_all(b"221 bye\r\n").await.unwrap();
                        return;
                    } else {
                        w.write_all(b"250 OK\r\n").await.unwrap();
                    }
                }
            });
        }
    });
    (port, box_)
}

type Inbox = Arc<Mutex<Vec<Value>>>;

async fn fake_pagerduty() -> (String, Inbox) {
    let inbox: Inbox = Arc::default();
    let i2 = inbox.clone();
    let app = axum::Router::new().route(
        "/v2/enqueue",
        axum::routing::post(move |Json(v): Json<Value>| {
            let i = i2.clone();
            async move {
                i.lock().unwrap().push(v);
                (StatusCode::ACCEPTED, Json(json!({"status": "success", "message": "Event processed", "dedup_key": "x"})))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/v2/enqueue"), inbox)
}

const RULES: &str = "/api/0/projects/studio/my-game/alert-rules/";

#[tokio::test(flavor = "multi_thread")]
async fn email_and_pagerduty() {
    let (port, mails) = smtp_sink().await;
    let (pd_url, pages) = fake_pagerduty().await;
    // SAFETY: the only test in this binary; set before anything reads it.
    unsafe { std::env::set_var("FLIGHTBOX_PAGERDUTY_API", &pd_url) };
    let t = TestApp::with_config(|c| {
        c.smtp = Some(flightbox::app::SmtpConfig { url: format!("smtp://127.0.0.1:{port}"), from: "flightbox <alerts@studio.test>".into() });
    });
    let key = "0123456789abcdef0123456789abcdef";
    let (s, rule) = t
        .api("POST", RULES, Some(json!({
            "name": "On call",
            "conditions": [{"type": "new_issue"}],
            "actions": [
                {"type": "email", "to": "dev@studio.test, lead@studio.test"},
                {"type": "pagerduty", "routing_key": key},
            ],
        })))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{rule}");
    assert_eq!(rule["actions"][0]["to"], json!(["dev@studio.test", "lead@studio.test"]));

    t.send_envelope(fresh_fixture("crashlab-mac/exception.envelope")).await;
    t.drain().await;

    // One message per recipient, plain text and HTML.
    let got = mails.lock().unwrap().clone();
    assert_eq!(got.len(), 2, "{got:?}");
    let mut rcpts: Vec<String> = got.iter().flat_map(|m| m.to.clone()).collect();
    rcpts.sort();
    assert_eq!(rcpts, ["<dev@studio.test>", "<lead@studio.test>"]);
    assert_eq!(got[0].from, "<alerts@studio.test>");
    let data = &got[0].data;
    assert!(data.contains("Subject: [flightbox] MY-GAME-1 - System.InvalidOperationException: Inventory\r\n owner is missing") || data.contains("Subject: [flightbox] MY-GAME-1 - System.InvalidOperationException: Inventory owner is missing"), "{data}");
    assert!(data.contains("multipart/alternative"));
    assert!(data.contains("text/plain") && data.contains("text/html"));

    // PagerDuty: Sentry's payload shape.
    let page = pages.lock().unwrap()[0].clone();
    assert_eq!(page["routing_key"], key);
    assert_eq!(page["event_action"], "trigger");
    assert_eq!(page["dedup_key"], "MY-GAME-1");
    assert_eq!(page["payload"]["severity"], "error");
    assert_eq!(page["payload"]["component"], "my-game");
    assert_eq!(page["client"], "flightbox");
    assert!(page["client_url"].as_str().unwrap().starts_with("http://flightbox.test/"));
    assert_eq!(page["payload"]["custom_details"]["Release"], "crashlab@1.0.0");

    // Both deliveries are logged, the routing key not shown.
    let rid = rule["id"].as_str().unwrap();
    let (_, log) = t.api("GET", &format!("{RULES}{rid}/deliveries/"), None).await;
    let rows: Vec<(String, String, bool)> = log
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["channel"].as_str().unwrap().to_string(), d["target"].as_str().unwrap().to_string(), d["ok"].as_bool().unwrap()))
        .collect();
    assert!(rows.contains(&("email".into(), "dev@studio.test, lead@studio.test".into(), true)), "{rows:?}");
    assert!(rows.contains(&("pagerduty".into(), "PagerDuty …cdef".into(), true)), "{rows:?}");

    // Bad actions are refused.
    for bad in [json!({"type": "email", "to": []}), json!({"type": "email", "to": "not-an-address"}), json!({"type": "pagerduty", "routing_key": "short"}), json!({"type": "pagerduty", "routing_key": key, "severity": "panic"})] {
        let (s, v) = t.api("POST", RULES, Some(json!({"name": "x", "conditions": [{"type": "new_issue"}], "actions": [bad.clone()]}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad} -> {v}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn email_without_smtp_says_so() {
    let t = TestApp::new();
    let (_, rule) = t.api("POST", RULES, Some(json!({"name": "m", "conditions": [{"type": "new_issue"}], "actions": [{"type": "email", "to": ["dev@studio.test"]}]}))).await;
    let rid = rule["id"].as_str().unwrap();
    let (s, v) = t.api("POST", &format!("{RULES}{rid}/test/"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let r = &v["results"][0];
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("FLIGHTBOX_SMTP_URL"), "{v}");
}
