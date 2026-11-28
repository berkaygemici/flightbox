//! The MCP endpoint, driven the way MCP clients drive it: both protocol eras, real events.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::{TestApp, fixture};
use serde_json::{Value, json};

async fn rpc(t: &TestApp, token: Option<&str>, version: Option<&str>, msg: Value) -> (StatusCode, Value) {
    let mut b = Request::post("/mcp").header("content-type", "application/json").header("accept", "application/json, text/event-stream");
    if let Some(tok) = token {
        b = b.header("authorization", format!("Bearer {tok}"));
    }
    if let Some(v) = version {
        b = b.header("mcp-protocol-version", v);
    }
    let (s, _, body) = t.request(b.body(Body::from(msg.to_string())).unwrap()).await;
    (s, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn text(v: &Value) -> String {
    v["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string()
}

async fn with_events() -> TestApp {
    let t = TestApp::new();
    t.store_pdb();
    for f in ["exception", "nullref", "anr"] {
        t.send_envelope(fixture(&format!("crashlab-mac/{f}.envelope"))).await;
    }
    t.drain().await;
    t
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_lifecycle_and_tools() {
    let t = with_events().await;
    let tok = t.user_token.clone();
    let tok = Some(tok.as_str());

    let (s, v) = rpc(&t, tok, None, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18", "a supported version is echoed");
    assert_eq!(v["result"]["serverInfo"]["name"], "flightbox");
    assert!(v["result"]["capabilities"]["tools"].is_object());
    // An unknown version gets our newest legacy one.
    let (_, v) = rpc(&t, tok, None, json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {"protocolVersion": "1999-01-01", "capabilities": {}}})).await;
    assert_eq!(v["result"]["protocolVersion"], "2025-11-25");

    // Notifications are accepted without a body.
    let (s, _) = rpc(&t, tok, Some("2025-06-18"), json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), json!({"jsonrpc": "2.0", "id": 3, "method": "ping"})).await;
    assert_eq!(v["result"], json!({}));

    let (_, v) = rpc(&t, tok, Some("2025-06-18"), json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"})).await;
    let names: Vec<&str> = v["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        vec![
            "list_projects", "get_project_overview", "list_issues", "get_issue", "get_event", "list_issue_events", "get_release_health",
            "get_issue_tag_values", "get_issue_chart", "get_issue_activity", "find_related_issues", "get_event_attachment", "get_usage",
            "list_alert_rules", "update_issue", "add_issue_comment", "link_issue"
        ]
    );
    assert!(v["result"].get("resultType").is_none(), "2026 fields stay out of legacy answers");

    let call = |id: i64, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});

    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(5, "list_projects", json!({}))).await;
    assert_eq!(text(&v), "Projects:\n- studio/my-game (my-game, platform unity)\n");

    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(6, "list_issues", json!({"sort": "date"}))).await;
    let out = text(&v);
    assert!(out.starts_with("3 issue(s) in studio/my-game for `is:unresolved`"), "{out}");
    assert!(out.contains("MY-GAME-1 [error, new] System.InvalidOperationException: Inventory owner is missing — 1 events, 1 players"), "{out}");

    // get_issue: the stack trace has the Portable PDB's file and line, crashing frame first.
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(7, "get_issue", json!({"issue": "MY-GAME-1"}))).await;
    assert_eq!(v["result"]["isError"], json!(false));
    let out = text(&v);
    assert!(out.starts_with("# MY-GAME-1: System.InvalidOperationException: Inventory owner is missing"), "{out}");
    assert!(out.contains("### Exception System.InvalidOperationException: Inventory owner is missing"), "{out}");
    assert!(out.contains("  0  [app] Inventory.CountItems at /crashlab/Assets/CrashLab/Inventory.cs:19  (Assembly-CSharp)\n"), "{out}");
    assert!(out.contains("  2  [app] CrashLab.Update at /crashlab/Assets/CrashLab/CrashLab.cs:59"), "{out}");
    assert!(out.contains("- os: "), "{out}");

    // Tool errors are results the model can read, not protocol errors.
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(8, "get_issue", json!({"issue": "MY-GAME-99"}))).await;
    assert_eq!(v["result"]["isError"], json!(true));
    assert!(text(&v).contains("404"), "{v}");
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(9, "no_such_tool", json!({}))).await;
    assert_eq!(v["error"]["code"], -32602);

    // A write goes through the same API and scopes as the web UI.
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(10, "update_issue", json!({"issue": "MY-GAME-1", "status": "resolved"}))).await;
    assert_eq!(text(&v), "MY-GAME-1 is now resolved, priority medium, unassigned.");
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(12, "update_issue", json!({"issue": "MY-GAME-2", "assignee": "me", "priority": "high"}))).await;
    assert_eq!(text(&v), "MY-GAME-2 is now unresolved (new), priority high, assigned to dev.");
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(13, "add_issue_comment", json!({"issue": "MY-GAME-2", "text": "Root cause: Inventory.NullRef reads a destroyed owner."}))).await;
    assert!(text(&v).starts_with("Comment "), "{v}");
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(13, "link_issue", json!({"issue": "MY-GAME-2", "url": "https://github.com/studio/game/issues/42"}))).await;
    assert_eq!(text(&v), "MY-GAME-2 linked to GitHub studio/game#42 (https://github.com/studio/game/issues/42).");
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(14, "get_issue", json!({"issue": "MY-GAME-2"}))).await;
    let out = text(&v);
    assert!(out.contains("- Priority: high\n- Assignee: dev (dev@example.com)\n- Comments: 1 (get_issue_activity)\n- Linked: GitHub studio/game#42 https://github.com/studio/game/issues/42"), "{out}");
    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(15, "get_issue_activity", json!({"issue": "MY-GAME-2"}))).await;
    assert!(text(&v).contains("note by dev: Root cause: Inventory.NullRef reads a destroyed owner."), "{}", text(&v));
    assert_eq!(t.query_str("SELECT status FROM issues WHERE short_id = 1"), "resolved");

    let (_, v) = rpc(&t, tok, Some("2025-06-18"), call(11, "get_project_overview", json!({}))).await;
    let out = text(&v);
    assert!(out.contains("Events: 3") && out.contains("Unresolved issues: 2"), "{out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn modern_revision() {
    let t = with_events().await;
    let tok = t.user_token.clone();
    let tok = Some(tok.as_str());
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {}});

    let (s, v) = rpc(&t, tok, Some("2026-07-28"), json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {"_meta": meta}})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["result"]["resultType"], "complete");
    assert_eq!(v["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(v["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "flightbox");

    let (_, v) = rpc(&t, tok, Some("2026-07-28"), json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {"_meta": meta}})).await;
    assert_eq!(v["result"]["resultType"], "complete");
    assert!(v["result"]["ttlMs"].is_number() && v["result"]["cacheScope"].is_string());

    let (_, v) = rpc(&t, tok, Some("2026-07-28"), json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"_meta": meta, "name": "get_issue", "arguments": {"issue": "MY-GAME-1"}}})).await;
    assert_eq!(v["result"]["resultType"], "complete");
    assert!(text(&v).contains("Inventory.cs:19"));

    // The body must carry the version, and agree with the header.
    let (s, v) = rpc(&t, tok, Some("2026-07-28"), json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {}})).await;
    assert_eq!((s, v["error"]["code"].clone()), (StatusCode::BAD_REQUEST, json!(-32602)));
    let (s, v) = rpc(&t, tok, Some("2025-06-18"), json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {"_meta": meta}})).await;
    assert_eq!((s, v["error"]["code"].clone()), (StatusCode::BAD_REQUEST, json!(-32020)));
    let (s, v) = rpc(&t, tok, Some("2026-07-28"), json!({"jsonrpc": "2.0", "id": 6, "method": "nope", "params": {"_meta": meta}})).await;
    assert_eq!((s, v["error"]["code"].clone()), (StatusCode::NOT_FOUND, json!(-32601)));
    // Unknown versions are refused with the list of supported ones.
    let (s, v) = rpc(&t, tok, Some("1900-01-01"), json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["error"]["code"], -32022);
    assert_eq!(v["error"]["data"]["requested"], "1900-01-01");
}

#[tokio::test(flavor = "multi_thread")]
async fn transport_guards() {
    let t = TestApp::new();
    let (s, _) = rpc(&t, None, None, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = rpc(&t, Some("sntryu_not_a_token"), None, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "list_projects"}})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["result"]["isError"], json!(true), "a bad token fails at the API, visibly");

    let (s, _, _) = t.request(Request::get("/mcp").body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);

    let req = Request::post("/mcp")
        .header("authorization", format!("Bearer {}", t.user_token))
        .header("origin", "https://evil.example")
        .header("host", "flightbox.test")
        .body(Body::from(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string()))
        .unwrap();
    assert_eq!(t.request(req).await.0, StatusCode::FORBIDDEN);
}

/// The exception fixture with the game's own diagnostics in `extra` (as the game sets them with
/// `SetExtra`, JSON in a string) and a Player.log attachment item, as sentry-dotnet attaches files.
fn exception_with_extra_and_log() -> Vec<u8> {
    let raw = fixture("crashlab-mac/exception.envelope");
    let mut lines = raw.split(|b| *b == b'\n');
    let head = lines.next().unwrap().to_vec();
    let _item = lines.next().unwrap();
    let payload = lines.next().unwrap();
    let mut ev: Value = serde_json::from_slice(payload).unwrap();
    ev["extra"] = json!({
        "load": "{\"phase\":\"playing\",\"scene\":\"Lobby\",\"longest_frame_ms\":485}",
        "memory": "{\"allocated_mb\":415,\"mono_heap_mb\":62}",
        "build": "nightly-42",
    });
    let ev = serde_json::to_vec(&ev).unwrap();
    let log = (1..=300).map(|i| format!("[{i:03}] frame ok")).collect::<Vec<_>>().join("\n") + "\nNullReferenceException at Inventory.CountItems";
    let mut out = head;
    out.extend_from_slice(format!("\n{{\"type\":\"event\",\"length\":{}}}\n", ev.len()).as_bytes());
    out.extend_from_slice(&ev);
    out.extend_from_slice(format!("\n{{\"type\":\"attachment\",\"length\":{},\"filename\":\"Player.log\",\"content_type\":\"text/plain\"}}\n", log.len()).as_bytes());
    out.extend_from_slice(log.as_bytes());
    out.push(b'\n');
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn diagnostics_tools() {
    let t = TestApp::new();
    t.store_pdb();
    t.send_envelope(exception_with_extra_and_log()).await;
    for f in ["nullref", "caught"] {
        t.send_envelope(fixture(&format!("crashlab-mac/{f}.envelope"))).await;
    }
    t.drain().await;
    let tok = t.user_token.clone();
    let call = |name: &'static str, args: Value| {
        let (t, tok) = (&t, tok.clone());
        async move {
            let (_, v) = rpc(t, Some(&tok), Some("2025-06-18"), json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}})).await;
            assert_eq!(v["result"]["isError"], json!(false), "{name}: {v}");
            v
        }
    };

    // The game's own data reaches the model, JSON strings expanded.
    let out = text(&call("get_issue", json!({"issue": "MY-GAME-1"})).await);
    assert!(out.contains("### Additional data"), "{out}");
    assert!(out.contains(r#"- load: {"longest_frame_ms":485,"phase":"playing","scene":"Lobby"}"#), "{out}");
    assert!(out.contains("- build: nightly-42"), "{out}");

    let out = text(&call("get_issue_tag_values", json!({"issue": "MY-GAME-1", "tag": "os"})).await);
    assert!(out.starts_with("os on MY-GAME-1 (1 events):\n- 100.0%  macOS 27.0.1"), "{out}");

    let out = text(&call("get_issue_chart", json!({"issue": "MY-GAME-1", "period": "14d"})).await);
    assert!(out.contains("(1 in total, peak 1 per day)"), "{out}");

    let out = text(&call("get_issue_activity", json!({"issue": "MY-GAME-1"})).await);
    assert!(out.contains("first_seen"), "{out}");

    // nullref and exception both blame Inventory: related by culprit or type.
    let out = text(&call("find_related_issues", json!({"issue": "MY-GAME-1"})).await);
    assert!(out.contains("Same culprit") && out.contains("MY-GAME-"), "{out}");

    // Attachments: listed, then the log's last lines.
    let out = text(&call("get_event_attachment", json!({"issue": "MY-GAME-1"})).await);
    assert!(out.contains("Player.log"), "{out}");
    let id = out.split("- id ").nth(1).unwrap().split(':').next().unwrap().to_string();
    let v = call("get_event_attachment", json!({"issue": "MY-GAME-1", "attachment": id, "lines": 20})).await;
    let out = text(&v);
    assert!(out.starts_with("Player.log: last 20 of 301 lines"), "{out}");
    assert!(out.contains("NullReferenceException at Inventory.CountItems") && !out.contains("[100] frame ok"), "{out}");

    let out = text(&call("get_usage", json!({"period": "24h"})).await);
    assert!(out.contains("accepted"), "{out}");

    let out = text(&call("list_alert_rules", json!({})).await);
    assert_eq!(out, "studio/my-game has no alert rules.");
}

/// The screenshot and scene hierarchy a real Unity player sent (crashlab, Sentry Unity 4.8.0,
/// AttachScreenshot and AttachViewHierarchy on), with the exception fixture's event.
fn exception_with_unity_attachments() -> Vec<u8> {
    let raw = fixture("crashlab-mac/exception.envelope");
    let mut out = raw.strip_suffix(b"\n").unwrap_or(&raw).to_vec();
    for (name, ty, ct) in [("view-hierarchy.json", "event.view_hierarchy", "application/json"), ("screenshot.jpg", "event.attachment", "image/jpeg")] {
        let bytes = fixture(&format!("crashlab-mac/{name}"));
        out.extend_from_slice(format!("\n{{\"type\":\"attachment\",\"length\":{},\"filename\":\"{name}\",\"attachment_type\":\"{ty}\",\"content_type\":\"{ct}\"}}\n", bytes.len()).as_bytes());
        out.extend_from_slice(&bytes);
    }
    out.push(b'\n');
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn screenshots_reach_the_model_as_images() {
    let t = TestApp::new();
    t.send_envelope(exception_with_unity_attachments()).await;
    t.drain().await;
    let tok = t.user_token.clone();
    let call = |args: Value| {
        let (t, tok) = (&t, tok.clone());
        async move { rpc(t, Some(&tok), Some("2025-06-18"), json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_event_attachment", "arguments": args}})).await.1 }
    };
    let list = text(&call(json!({"issue": "MY-GAME-1"})).await);
    assert!(list.contains("view-hierarchy.json (event.view_hierarchy, 471 bytes)"), "{list}");
    let shot = list.lines().find(|l| l.contains("screenshot.jpg")).unwrap().split("- id ").nth(1).unwrap().split(':').next().unwrap().to_string();
    let v = call(json!({"issue": "MY-GAME-1", "attachment": shot})).await;
    assert_eq!(v["result"]["content"][1]["type"], "image");
    assert_eq!(v["result"]["content"][1]["mimeType"], "image/jpeg");
    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD.decode(v["result"]["content"][1]["data"].as_str().unwrap()).unwrap();
    assert_eq!(decoded, fixture("crashlab-mac/screenshot.jpg"), "the image arrives byte for byte");
    // The hierarchy is JSON text the model can read.
    let vh = list.lines().find(|l| l.contains("view-hierarchy")).unwrap().split("- id ").nth(1).unwrap().split(':').next().unwrap().to_string();
    let out = text(&call(json!({"issue": "MY-GAME-1", "attachment": vh})).await);
    assert!(out.contains("\"Main Camera\""), "{out}");
}
