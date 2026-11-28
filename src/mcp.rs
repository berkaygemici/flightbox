//! An MCP server (Model Context Protocol) at `/mcp`, so AI coding assistants can look at crashes:
//! search issues, read a stack trace with file and line, check release health, resolve an issue.
//!
//! Transport is Streamable HTTP with plain JSON answers (no SSE stream), authenticated with the
//! same API tokens `sentry-cli` uses (`Authorization: Bearer …`). Both protocol eras are served:
//! the `initialize` lifecycle of 2024-11-05 … 2025-11-25, and the stateless 2026-07-28 revision
//! (`server/discover`, per-request `_meta`, `resultType`). References:
//! <https://modelcontextprotocol.io/specification/2025-06-18/basic/transports>,
//! <https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http>.
//!
//! Tools call the HTTP API in-process with the caller's own token, so they see exactly what the
//! token may see and nothing more.

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::server::AppState;

pub const MODERN: &str = "2026-07-28";
/// Versions with the `initialize` lifecycle, newest first.
pub const LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "flightbox collects crashes and errors from Unity games (Sentry SDK compatible). \
Start with list_issues (unresolved, most recent first) or get_project_overview; get_issue returns the latest \
event's stack trace with file:line for in-app frames, breadcrumbs and device context. Issue ids look like \
MY-GAME-4 or are plain numbers. Releases are named like my-game@1.2.0.";

pub fn router() -> Router<AppState> {
    Router::new().route("/mcp", post(handle).get(no_stream).delete(no_stream))
}

/// No server-initiated stream is offered: GET (and DELETE of a session) answer 405, as both
/// revisions allow.
async fn no_stream() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")], "").into_response()
}

fn rpc_error(id: &Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut e = json!({"code": code, "message": message});
    if let Some(d) = data {
        e["data"] = d;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": e})
}

fn json_response(status: StatusCode, v: &Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response()
}

/// DNS rebinding guard: a browser page on another origin must not drive this endpoint. Requests
/// without an `Origin` (every non-browser client) pass.
fn origin_ok(headers: &HeaderMap, public_url: Option<&str>) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return true };
    let own = public_url.map(|u| u.trim_end_matches('/')).unwrap_or("");
    if !own.is_empty() && origin.eq_ignore_ascii_case(own) {
        return true;
    }
    // A host header match covers deployments without FLIGHTBOX_URL.
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    origin.split("://").nth(1).is_some_and(|o| !host.is_empty() && o.eq_ignore_ascii_case(host))
}

async fn handle(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if !origin_ok(&headers, app.config.public_url.as_deref()) {
        return json_response(StatusCode::FORBIDDEN, &rpc_error(&Value::Null, -32600, "Origin not allowed", None));
    }
    let Some(auth) = headers.get(header::AUTHORIZATION).filter(|v| v.to_str().is_ok_and(|s| s.to_ascii_lowercase().starts_with("bearer "))).cloned() else {
        let mut r = json_response(StatusCode::UNAUTHORIZED, &rpc_error(&Value::Null, -32001, "An API token is required: Authorization: Bearer <token>", None));
        r.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"flightbox\""));
        return r;
    };
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return json_response(StatusCode::BAD_REQUEST, &rpc_error(&Value::Null, -32700, &format!("Parse error: {e}"), None)),
    };
    let header_version = headers.get("mcp-protocol-version").and_then(|v| v.to_str().ok()).map(str::to_string);
    if let Some(v) = &header_version
        && v != MODERN
        && !LEGACY.contains(&v.as_str())
    {
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        return json_response(
            StatusCode::BAD_REQUEST,
            &rpc_error(&id, -32022, "Unsupported protocol version", Some(json!({"supported": supported(), "requested": v}))),
        );
    }
    // A batch (allowed by 2025-03-26 only) is answered as a batch.
    if let Value::Array(items) = &msg {
        let mut out = Vec::new();
        for m in items {
            if let Some((_, v)) = dispatch(&app, &auth, header_version.as_deref(), m).await {
                out.push(v);
            }
        }
        return if out.is_empty() { StatusCode::ACCEPTED.into_response() } else { json_response(StatusCode::OK, &Value::Array(out)) };
    }
    match dispatch(&app, &auth, header_version.as_deref(), &msg).await {
        None => StatusCode::ACCEPTED.into_response(),
        Some((status, v)) => json_response(status, &v),
    }
}

fn supported() -> Vec<&'static str> {
    std::iter::once(MODERN).chain(LEGACY.iter().copied()).collect()
}

/// Handles one JSON-RPC message. Notifications and responses get no answer (202).
async fn dispatch(app: &AppState, auth: &HeaderValue, header_version: Option<&str>, m: &Value) -> Option<(StatusCode, Value)> {
    let id = m.get("id").cloned()?;
    let Some(method) = m.get("method").and_then(Value::as_str) else {
        // A response from the client to something we never asked: accept and ignore.
        return None;
    };
    let params = m.get("params").cloned().unwrap_or(json!({}));
    let meta_version = params.pointer("/_meta/io.modelcontextprotocol~1protocolVersion").and_then(Value::as_str);
    let modern = header_version == Some(MODERN) || meta_version == Some(MODERN);
    if modern && method != "initialize" {
        // 2026-07-28: the body is the source of truth and must agree with the header.
        match (meta_version, header_version) {
            (None, _) => return Some((StatusCode::BAD_REQUEST, rpc_error(&id, -32602, "_meta io.modelcontextprotocol/protocolVersion is required", None))),
            (Some(mv), Some(hv)) if mv != hv => return Some((StatusCode::BAD_REQUEST, rpc_error(&id, -32020, "MCP-Protocol-Version header does not match _meta", None))),
            _ => {}
        }
        if params.pointer("/_meta/io.modelcontextprotocol~1clientCapabilities").is_none() {
            return Some((StatusCode::BAD_REQUEST, rpc_error(&id, -32602, "_meta io.modelcontextprotocol/clientCapabilities is required", None)));
        }
    }
    let ok = |result: Value| Some((StatusCode::OK, json!({"jsonrpc": "2.0", "id": id, "result": result})));
    let server_info = json!({"name": "flightbox", "title": "flightbox", "version": env!("CARGO_PKG_VERSION")});
    let capabilities = json!({"tools": {"listChanged": false}});
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(LEGACY[0]);
            // Same version when supported, else our newest legacy one (the client decides).
            let version = if LEGACY.contains(&asked) { asked } else { LEGACY[0] };
            ok(json!({"protocolVersion": version, "capabilities": capabilities, "serverInfo": server_info, "instructions": INSTRUCTIONS}))
        }
        "server/discover" => ok(json!({
            "resultType": "complete",
            "supportedVersions": supported(),
            "capabilities": capabilities,
            "instructions": INSTRUCTIONS,
            "ttlMs": 3_600_000,
            "cacheScope": "public",
            "_meta": {"io.modelcontextprotocol/serverInfo": server_info},
        })),
        "ping" => ok(json!({})),
        "tools/list" => {
            let mut r = json!({"tools": tools()});
            if modern {
                r["resultType"] = json!("complete");
                r["ttlMs"] = json!(3_600_000);
                r["cacheScope"] = json!("public");
            }
            ok(r)
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if !tools().iter().any(|t| t["name"] == name) {
                let status = if modern { StatusCode::BAD_REQUEST } else { StatusCode::OK };
                return Some((status, rpc_error(&id, -32602, &format!("Unknown tool: {name}"), None)));
            }
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let ctx = Ctx { app, auth };
            // Tool failures are results with isError, so the model can read and correct them.
            let (content, is_error) = match call_tool(&ctx, name, &args).await {
                Ok(c) => (c, false),
                Err(e) => (vec![json!({"type": "text", "text": e})], true),
            };
            let mut r = json!({"content": content, "isError": is_error});
            if modern {
                r["resultType"] = json!("complete");
            }
            ok(r)
        }
        _ => {
            let status = if modern { StatusCode::NOT_FOUND } else { StatusCode::OK };
            Some((status, rpc_error(&id, -32601, &format!("Method not found: {method}"), None)))
        }
    }
}

// ---- Tools ---------------------------------------------------------------------------------------

fn tools() -> Vec<Value> {
    let project = json!({"type": "string", "description": "Project slug, or organization/project. Optional when the token sees one project."});
    let issue = json!({"type": "string", "description": "Issue short id (MY-GAME-4) or number."});
    let read = json!({"readOnlyHint": true, "openWorldHint": false});
    vec![
        json!({
            "name": "list_projects", "title": "List projects",
            "description": "Organizations and projects this token can see, with their slugs.",
            "inputSchema": {"type": "object", "properties": {}}, "annotations": read,
        }),
        json!({
            "name": "get_project_overview", "title": "Project overview",
            "description": "How a project is doing over a period: events, crashes, new issues, regressions, players affected, crash-free rate of recent releases, and the most frequent unresolved issues.",
            "inputSchema": {"type": "object", "properties": {
                "project": project,
                "period": {"type": "string", "description": "24h, 7d, 14d (default), 30d or 90d."},
                "environment": {"type": "string", "description": "Only this environment, e.g. production."},
            }}, "annotations": read,
        }),
        json!({
            "name": "list_issues", "title": "Search issues",
            "description": "Issues (grouped errors and crashes) of a project. The query uses Sentry's search syntax: is:unresolved (default), is:crash, is:new, is:regressed, is:resolved, is:ignored, release:\"my-game@1.2.0\", firstRelease:…, level:fatal, os.name:Windows, any tag key:value, and free text.",
            "inputSchema": {"type": "object", "properties": {
                "project": project,
                "query": {"type": "string", "description": "Search, e.g. 'is:unresolved is:crash'. Default: is:unresolved."},
                "sort": {"type": "string", "enum": ["date", "freq", "user", "new", "priority"], "description": "date = last seen (default), freq = events, user = players, new = first seen."},
                "environment": {"type": "string"},
                "period": {"type": "string", "description": "Only issues seen in this period: 24h, 7d, 14d (default), 30d, 90d."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "description": "Default 20."},
            }}, "annotations": read,
        }),
        json!({
            "name": "get_issue", "title": "Get issue with stack trace",
            "description": "One issue: status, counts, first and last seen, where it happens (tag distribution), and its latest event: exception, stack trace (crashing frame first, in-app frames with file:line and source), breadcrumbs, device/OS/GPU/Unity context. Use this to start fixing a crash.",
            "inputSchema": {"type": "object", "properties": {
                "issue": issue,
                "project": project,
                "all_frames": {"type": "boolean", "description": "Show every frame instead of folding engine/system frames."},
            }, "required": ["issue"]}, "annotations": read,
        }),
        json!({
            "name": "get_event", "title": "Get one event",
            "description": "A specific event of an issue (latest, oldest or an event id), formatted like get_issue's event part. Use list_issue_events to find ids.",
            "inputSchema": {"type": "object", "properties": {
                "issue": issue,
                "event": {"type": "string", "description": "latest (default), oldest, or a 32-character event id."},
                "project": project,
                "all_frames": {"type": "boolean"},
            }, "required": ["issue"]}, "annotations": read,
        }),
        json!({
            "name": "list_issue_events", "title": "List events of an issue",
            "description": "Recent events of an issue with release, environment, OS and device, to compare occurrences.",
            "inputSchema": {"type": "object", "properties": {
                "issue": issue, "project": project,
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "description": "Default 20."},
            }, "required": ["issue"]}, "annotations": read,
        }),
        json!({
            "name": "get_release_health", "title": "Release health",
            "description": "Crash-free sessions and players per release (last 90 days). With release, that release's numbers and the issues first seen in it.",
            "inputSchema": {"type": "object", "properties": {
                "project": project,
                "release": {"type": "string", "description": "Full release name, e.g. my-game@1.2.0. Omit to list releases."},
                "environment": {"type": "string"},
            }}, "annotations": read,
        }),
        json!({
            "name": "get_issue_tag_values", "title": "Tag distribution of an issue",
            "description": "Every value of one tag on an issue's events with counts and shares, e.g. which releases, OS versions, GPUs, scenes or environments it happens on. get_issue lists the tag keys.",
            "inputSchema": {"type": "object", "properties": {"issue": issue, "tag": {"type": "string", "description": "Tag key, e.g. release, os, gpu.name, environment."}, "project": project}, "required": ["issue", "tag"]},
            "annotations": read,
        }),
        json!({
            "name": "get_issue_chart", "title": "Issue over time",
            "description": "Events of an issue per hour (last 24 hours) or per day (last 14 days), to see whether it is new, steady, spiking or fading.",
            "inputSchema": {"type": "object", "properties": {"issue": issue, "period": {"type": "string", "enum": ["24h", "14d"]}, "project": project}, "required": ["issue"]},
            "annotations": read,
        }),
        json!({
            "name": "get_issue_activity", "title": "Issue history",
            "description": "What happened to an issue: first seen, resolved, regressed, ignored, merged, assigned, and the team's comments, oldest first.",
            "inputSchema": {"type": "object", "properties": {"issue": issue, "project": project}, "required": ["issue"]},
            "annotations": read,
        }),
        json!({
            "name": "find_related_issues", "title": "Related issues",
            "description": "Other issues of the project that are probably the same problem: the same culprit (function and file) or the same exception type.",
            "inputSchema": {"type": "object", "properties": {"issue": issue, "project": project}, "required": ["issue"]},
            "annotations": read,
        }),
        json!({
            "name": "get_event_attachment", "title": "Event attachments",
            "description": "Lists an event's attachments (Player.log, screenshots, minidumps). With attachment, returns a text file's content (logs: the last lines) or an image; minidumps are only described.",
            "inputSchema": {"type": "object", "properties": {
                "issue": issue, "project": project,
                "event": {"type": "string", "description": "latest (default), oldest, or an event id."},
                "attachment": {"type": "string", "description": "Attachment id from the listing."},
                "lines": {"type": "integer", "minimum": 10, "maximum": 2000, "description": "For text files: how many last lines to return (default 200)."},
            }, "required": ["issue"]},
            "annotations": read,
        }),
        json!({
            "name": "get_usage", "title": "Accepted and dropped events",
            "description": "How many events the game sent and what happened to them: stored, rate limited by this server, filtered, or discarded by the SDK itself (before_send, sampling, network), by reason.",
            "inputSchema": {"type": "object", "properties": {"project": project, "period": {"type": "string", "description": "24h, 7d, 14d (default) or 30d."}}},
            "annotations": read,
        }),
        json!({
            "name": "list_alert_rules", "title": "Alert rules",
            "description": "The project's alert rules: when they fire, where they send, and their last delivery.",
            "inputSchema": {"type": "object", "properties": {"project": project}},
            "annotations": read,
        }),
        json!({
            "name": "update_issue", "title": "Update an issue",
            "description": "Changes an issue: status (resolved_next_release resolves it once a newer release appears; ignored stays ignored until it escalates), assignee (an email, a name, \"me\" or \"none\") and priority. Pass only what should change.",
            "inputSchema": {"type": "object", "properties": {
                "issue": issue, "project": project,
                "status": {"type": "string", "enum": ["resolved", "resolved_next_release", "ignored", "unresolved"]},
                "assignee": {"type": "string", "description": "Email or name of a member, \"me\", or \"none\" to unassign."},
                "priority": {"type": "string", "enum": ["high", "medium", "low"]},
            }, "required": ["issue"]},
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
        }),
        json!({
            "name": "add_issue_comment", "title": "Comment on an issue",
            "description": "Adds a comment to an issue's activity, visible to the whole team: findings, a root cause, the fix's commit. Never post secrets.",
            "inputSchema": {"type": "object", "properties": {"issue": issue, "project": project, "text": {"type": "string"}}, "required": ["issue", "text"]},
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false},
        }),
        json!({
            "name": "link_issue", "title": "Link an issue to a ticket",
            "description": "Links an issue to a ticket elsewhere (a GitHub issue or pull request, a Jira or Linear ticket) so the team sees where the fix is tracked. Linking the same URL twice does nothing.",
            "inputSchema": {"type": "object", "properties": {"issue": issue, "project": project, "url": {"type": "string", "description": "The ticket's http(s) URL"}, "title": {"type": "string", "description": "Optional label; defaults to e.g. \"GitHub owner/repo#12\""}}, "required": ["issue", "url"]},
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
        }),
    ]
}

struct Ctx<'a> {
    app: &'a AppState,
    auth: &'a HeaderValue,
}

impl Ctx<'_> {
    /// Calls the HTTP API in-process with the caller's token.
    async fn api(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mut req = Request::builder().method(method).uri(path).header(header::AUTHORIZATION, self.auth.clone());
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let resp = crate::server::router(self.app.clone()).oneshot(req.body(body).map_err(|e| e.to_string())?).await.unwrap_or_else(|e| match e {});
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 64 << 20).await.map_err(|e| e.to_string())?;
        let v: Value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap_or(Value::Null) };
        if !status.is_success() {
            let detail = v.get("detail").and_then(Value::as_str).unwrap_or("request failed");
            return Err(format!("{detail} (HTTP {})", status.as_u16()));
        }
        Ok(v)
    }

    /// The raw body and content type of a GET (attachment downloads).
    async fn get_raw(&self, path: &str) -> Result<(String, Vec<u8>), String> {
        let req = Request::builder().method(Method::GET).uri(path).header(header::AUTHORIZATION, self.auth.clone()).body(Body::empty()).map_err(|e| e.to_string())?;
        let resp = crate::server::router(self.app.clone()).oneshot(req).await.unwrap_or_else(|e| match e {});
        let status = resp.status();
        let ct = resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
        let bytes = axum::body::to_bytes(resp.into_body(), 64 << 20).await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            let detail = serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v["detail"].as_str().map(str::to_string)).unwrap_or_else(|| "request failed".into());
            return Err(format!("{detail} (HTTP {})", status.as_u16()));
        }
        Ok((ct, bytes.to_vec()))
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        self.api(Method::GET, path, None).await
    }

    /// Resolves `project` (slug or org/slug, optional when only one project is visible).
    async fn project(&self, arg: Option<&str>) -> Result<(String, String), String> {
        if let Some((o, p)) = arg.and_then(|a| a.split_once('/')) {
            return Ok((o.to_string(), p.to_string()));
        }
        let mut all = Vec::new();
        for o in self.get("/api/0/organizations/").await?.as_array().cloned().unwrap_or_default() {
            let org = o["slug"].as_str().unwrap_or("").to_string();
            for p in self.get(&format!("/api/0/organizations/{org}/projects/")).await?.as_array().cloned().unwrap_or_default() {
                all.push((org.clone(), p["slug"].as_str().unwrap_or("").to_string()));
            }
        }
        let matching: Vec<_> = all.iter().filter(|(_, p)| arg.is_none_or(|a| a == p)).cloned().collect();
        match matching.len() {
            1 => Ok(matching[0].clone()),
            0 if arg.is_some() => Err(format!("No project {:?}. Projects: {}", arg.unwrap_or(""), all.iter().map(|(o, p)| format!("{o}/{p}")).collect::<Vec<_>>().join(", "))),
            0 => Err("This token sees no projects.".into()),
            _ => Err(format!("Several projects; pass project as one of: {}", matching.iter().map(|(o, p)| format!("{o}/{p}")).collect::<Vec<_>>().join(", "))),
        }
    }
}

fn arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Runs a tool; most answer with one text block, attachments may add an image.
async fn call_tool(ctx: &Ctx<'_>, name: &str, args: &Value) -> Result<Vec<Value>, String> {
    if name == "get_event_attachment" {
        return attachment_tool(ctx, args).await;
    }
    call_text_tool(ctx, name, args).await.map(|t| vec![json!({"type": "text", "text": t})])
}

/// An issue by short id or number, with its organization.
async fn resolve_issue(ctx: &Ctx<'_>, args: &Value) -> Result<(String, Value), String> {
    let (org, _) = ctx.project(arg(args, "project")).await?;
    let id = arg(args, "issue").ok_or("issue is required")?;
    let issue = ctx.get(&format!("/api/0/organizations/{org}/issues/{}/", enc(id))).await?;
    Ok((org, issue))
}

async fn attachment_tool(ctx: &Ctx<'_>, args: &Value) -> Result<Vec<Value>, String> {
    let (org, issue) = resolve_issue(ctx, args).await?;
    let iid = issue["id"].as_str().unwrap_or("");
    let which = arg(args, "event").unwrap_or("latest");
    let event = ctx.get(&format!("/api/0/organizations/{org}/issues/{iid}/events/{}/", enc(which))).await?;
    let eid = event["eventID"].as_str().unwrap_or("");
    let project = issue["project"]["slug"].as_str().unwrap_or("");
    let atts = event["attachments"].as_array().cloned().unwrap_or_default();
    let Some(want) = arg(args, "attachment") else {
        if atts.is_empty() {
            return Ok(vec![json!({"type": "text", "text": format!("Event {eid} has no attachments.")})]);
        }
        let mut out = format!("Attachments of event {eid}:\n");
        for a in &atts {
            out += &format!("- id {}: {} ({}, {} bytes)\n", a["id"].as_str().unwrap_or(""), a["name"].as_str().unwrap_or(""), a["type"].as_str().unwrap_or(""), a["size"]);
        }
        out += "Pass attachment=<id> to read one.";
        return Ok(vec![json!({"type": "text", "text": out})]);
    };
    let a = atts.iter().find(|a| a["id"].as_str() == Some(want)).ok_or_else(|| format!("No attachment {want} on event {eid}"))?;
    let name = a["name"].as_str().unwrap_or("");
    if a["type"] == "event.minidump" {
        return Ok(vec![json!({"type": "text", "text": format!("{name} is a minidump ({} bytes): binary, already symbolicated into the event's stack traces (get_event with all_frames). Admins can download it from the web UI.", a["size"])})]);
    }
    let (ct, bytes) = ctx.get_raw(&format!("/api/0/projects/{org}/{project}/events/{eid}/attachments/{want}/")).await?;
    let lower = name.to_ascii_lowercase();
    let image = ct.starts_with("image/") || [".png", ".jpg", ".jpeg", ".webp"].iter().any(|e| lower.ends_with(e));
    if image {
        use base64::Engine;
        let mime = if ct.starts_with("image/") { ct } else if lower.ends_with(".png") { "image/png".into() } else { "image/jpeg".into() };
        return Ok(vec![
            json!({"type": "text", "text": format!("{name} ({} bytes)", bytes.len())}),
            json!({"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(&bytes), "mimeType": mime}),
        ]);
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let keep = args.get("lines").and_then(Value::as_u64).unwrap_or(200).clamp(10, 2000) as usize;
    let start = lines.len().saturating_sub(keep);
    let head = if start > 0 { format!("{name}: last {} of {} lines\n", lines.len() - start, lines.len()) } else { format!("{name}: {} lines\n", lines.len()) };
    Ok(vec![json!({"type": "text", "text": format!("{head}```\n{}\n```", lines[start..].join("\n"))})])
}

async fn call_text_tool(ctx: &Ctx<'_>, name: &str, args: &Value) -> Result<String, String> {
    let project_arg = arg(args, "project");
    match name {
        "list_projects" => {
            let mut out = String::from("Projects:\n");
            for o in ctx.get("/api/0/organizations/").await?.as_array().cloned().unwrap_or_default() {
                let org = o["slug"].as_str().unwrap_or("");
                for p in ctx.get(&format!("/api/0/organizations/{org}/projects/")).await?.as_array().cloned().unwrap_or_default() {
                    out += &format!("- {org}/{} ({}, platform {})\n", p["slug"].as_str().unwrap_or(""), p["name"].as_str().unwrap_or(""), p["platform"].as_str().unwrap_or("?"));
                }
            }
            Ok(out)
        }
        "get_project_overview" => {
            let (org, p) = ctx.project(project_arg).await?;
            let period = arg(args, "period").unwrap_or("14d");
            let env = arg(args, "environment").map(|e| format!("&environment={}", enc(e))).unwrap_or_default();
            let ov = ctx.get(&format!("/api/0/projects/{org}/{p}/overview/?statsPeriod={}{env}", enc(period))).await?;
            let sum = |k: &str| ov[k].as_array().map(|a| a.iter().map(|x| x[1].as_i64().unwrap_or(0)).sum::<i64>()).unwrap_or(0);
            let mut out = format!(
                "# {org}/{p}, last {period}{}\n\nEvents: {}\nCrashes: {}\nNew issues: {}\nRegressions: {}\nPlayers affected: {}\nUnresolved issues: {}\n",
                arg(args, "environment").map(|e| format!(" ({e})")).unwrap_or_default(),
                sum("events"), sum("crashes"), ov["newIssues"], ov["regressions"], ov["usersAffected"], ov["unresolvedIssues"],
            );
            if let Some(rels) = ov["releases"].as_array().filter(|r| !r.is_empty()) {
                out += "\n## Release health\n";
                for r in rels.iter().take(5) {
                    out += &health_line(r["version"].as_str().unwrap_or("?"), &r["health"]);
                }
            }
            let issues = ctx.get(&format!("/api/0/projects/{org}/{p}/issues/?query=is%3Aunresolved&sort=freq&limit=5&statsPeriod={}{env}", enc(period))).await?;
            out += "\n## Most frequent unresolved issues\n";
            out += &issue_lines(&issues);
            Ok(out)
        }
        "list_issues" => {
            let (org, p) = ctx.project(project_arg).await?;
            let query = arg(args, "query").unwrap_or("is:unresolved");
            let sort = arg(args, "sort").unwrap_or("date");
            let period = arg(args, "period").unwrap_or("14d");
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(20).clamp(1, 100);
            let env = arg(args, "environment").map(|e| format!("&environment={}", enc(e))).unwrap_or_default();
            let issues = ctx
                .get(&format!("/api/0/projects/{org}/{p}/issues/?query={}&sort={}&statsPeriod={}&limit={limit}{env}", enc(query), enc(sort), enc(period)))
                .await?;
            let n = issues.as_array().map(Vec::len).unwrap_or(0);
            Ok(format!("{n} issue(s) in {org}/{p} for `{query}` (sort {sort}, last {period}):\n{}", issue_lines(&issues)))
        }
        "get_issue" | "get_event" => {
            let (org, _) = ctx.project(project_arg).await?;
            let id = arg(args, "issue").ok_or("issue is required")?;
            let issue = ctx.get(&format!("/api/0/organizations/{org}/issues/{}/", enc(id))).await?;
            let iid = issue["id"].as_str().unwrap_or(id).to_string();
            let which = if name == "get_event" { arg(args, "event").unwrap_or("latest") } else { "latest" };
            let event = ctx.get(&format!("/api/0/organizations/{org}/issues/{iid}/events/{}/", enc(which))).await.ok();
            let all = args.get("all_frames").and_then(Value::as_bool).unwrap_or(false);
            let mut out = if name == "get_issue" { issue_text(&issue) } else { format!("# {} {}\n", issue["shortId"].as_str().unwrap_or(""), issue["title"].as_str().unwrap_or("")) };
            // Suspect commits: commits in the release that changed the files the stack points at.
            if let Some(eid) = event.as_ref().and_then(|e| e["eventID"].as_str())
                && let Ok(sc) = ctx.get(&format!("/api/0/projects/{org}/{}/events/{eid}/committers/", event.as_ref().and_then(|e| e["projectSlug"].as_str()).or(issue["project"]["slug"].as_str()).unwrap_or(""))).await
            {
                for c in sc["committers"].as_array().into_iter().flatten().take(3) {
                    for cm in c["commits"].as_array().into_iter().flatten().take(2) {
                        out += &format!(
                            "- Suspect commit: {} \"{}\" by {} (changed {})\n",
                            cm["id"].as_str().unwrap_or("").chars().take(12).collect::<String>(),
                            cm["message"].as_str().unwrap_or("").lines().next().unwrap_or(""),
                            c["author"]["name"].as_str().or(c["author"]["email"].as_str()).unwrap_or("?"),
                            cm["files"][0].as_str().unwrap_or("?"),
                        );
                    }
                }
            }
            match event {
                Some(e) => out += &event_text(&e, all),
                None => out += "\nNo stored event (it may have expired under the retention settings).\n",
            }
            Ok(out)
        }
        "list_issue_events" => {
            let (org, _) = ctx.project(project_arg).await?;
            let id = arg(args, "issue").ok_or("issue is required")?;
            let issue = ctx.get(&format!("/api/0/organizations/{org}/issues/{}/", enc(id))).await?;
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(20).clamp(1, 100);
            let events = ctx.get(&format!("/api/0/organizations/{org}/issues/{}/events/?limit={limit}", issue["id"].as_str().unwrap_or(id))).await?;
            let mut out = format!("Events of {} ({} in total), newest first:\n", issue["shortId"].as_str().unwrap_or(id), issue["count"].as_str().unwrap_or("?"));
            for e in events.as_array().cloned().unwrap_or_default() {
                let tag = |k: &str| e["tags"].as_array().and_then(|t| t.iter().find(|x| x["key"] == k)).and_then(|x| x["value"].as_str()).unwrap_or("-").to_string();
                out += &format!(
                    "- {} · {} · release {} · {} · {} · {}\n",
                    e["eventID"].as_str().unwrap_or(""), e["dateCreated"].as_str().unwrap_or(""), e["release"].as_str().unwrap_or("-"),
                    e["environment"].as_str().unwrap_or("-"), tag("os"), tag("device"),
                );
            }
            Ok(out)
        }
        "get_release_health" => {
            let (org, p) = ctx.project(project_arg).await?;
            match arg(args, "release") {
                None => {
                    let rels = ctx.get(&format!("/api/0/projects/{org}/{p}/releases/?statsPeriod=90d")).await?;
                    let mut out = format!("Releases of {org}/{p} (last 90 days), newest first:\n");
                    for r in rels.as_array().cloned().unwrap_or_default().iter().take(20) {
                        let h = r["projects"].as_array().and_then(|ps| ps.iter().find(|x| x["slug"] == p.as_str())).map(|x| x["healthData"].clone()).unwrap_or(Value::Null);
                        out += &health_line(r["version"].as_str().unwrap_or("?"), &h);
                    }
                    Ok(out)
                }
                Some(rel) => {
                    let env = arg(args, "environment").map(|e| format!("&environment={}", enc(e))).unwrap_or_default();
                    let h = ctx.get(&format!("/api/0/projects/{org}/{p}/releases/{}/health/?statsPeriod=90d{env}", enc(rel))).await?;
                    let new = ctx.get(&format!("/api/0/projects/{org}/{p}/issues/?query={}&sort=freq&limit=10&statsPeriod=90d", enc(&format!("firstRelease:\"{rel}\"")))).await?;
                    Ok(format!("{}\nIssues first seen in {rel}:\n{}", health_line(rel, &h), issue_lines(&new)))
                }
            }
        }
        "get_issue_tag_values" => {
            let (org, issue) = resolve_issue(ctx, args).await?;
            let key = arg(args, "tag").ok_or("tag is required")?;
            let vals = ctx.get(&format!("/api/0/organizations/{org}/issues/{}/tags/{}/values/", issue["id"].as_str().unwrap_or(""), enc(key))).await?;
            let list = vals.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                let keys: Vec<String> = issue["tags"].as_array().cloned().unwrap_or_default().iter().filter_map(|t| t["key"].as_str().map(str::to_string)).collect();
                return Ok(format!("No values for tag {key}. Tags on this issue: {}", keys.join(", ")));
            }
            let total: i64 = list.iter().map(|v| v["count"].as_i64().unwrap_or(0)).sum::<i64>().max(1);
            let mut out = format!("{} on {} ({total} events):\n", key, issue["shortId"].as_str().unwrap_or(""));
            for v in list.iter().take(50) {
                let n = v["count"].as_i64().unwrap_or(0);
                out += &format!("- {:>5.1}%  {}  ({n} events, last {})\n", n as f64 * 100.0 / total as f64, v["value"].as_str().unwrap_or(""), v["lastSeen"].as_str().unwrap_or("?"));
            }
            if list.len() > 50 {
                out += &format!("… {} more values\n", list.len() - 50);
            }
            Ok(out)
        }
        "get_issue_chart" => {
            let (_, issue) = resolve_issue(ctx, args).await?;
            let period = arg(args, "period").unwrap_or("14d");
            let key = if period == "24h" { "24h" } else { "30d" };
            let points = issue["stats"][key].as_array().cloned().unwrap_or_default();
            let max = points.iter().map(|p| p[1].as_i64().unwrap_or(0)).max().unwrap_or(0).max(1);
            let bars = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
            let spark: String = points.iter().map(|p| { let v = p[1].as_i64().unwrap_or(0); if v == 0 { ' ' } else { bars[((v * 7) / max) as usize] } }).collect();
            let total: i64 = points.iter().map(|p| p[1].as_i64().unwrap_or(0)).sum();
            let mut out = format!("{} events of {}, {} ({total} in total, peak {max} per {}):\n[{spark}]\n", issue["shortId"].as_str().unwrap_or(""), issue["title"].as_str().unwrap_or(""),
                if key == "24h" { "last 24 hours" } else { "last 14 days" }, if key == "24h" { "hour" } else { "day" });
            for p in points.iter().filter(|p| p[1].as_i64().unwrap_or(0) > 0) {
                let t = p[0].as_i64().unwrap_or(0);
                let when = time::OffsetDateTime::from_unix_timestamp(t).map(|d| if key == "24h" { format!("{:02}:00", d.hour()) } else { format!("{}-{:02}-{:02}", d.year(), d.month() as u8, d.day()) }).unwrap_or_default();
                out += &format!("- {when}: {}\n", p[1]);
            }
            Ok(out)
        }
        "get_issue_activity" => {
            let (_, issue) = resolve_issue(ctx, args).await?;
            let mut acts = issue["activity"].as_array().cloned().unwrap_or_default();
            acts.reverse();
            let mut out = format!("History of {}:\n", issue["shortId"].as_str().unwrap_or(""));
            for a in &acts {
                let who = a["user"]["name"].as_str().or(a["user"]["email"].as_str()).map(|u| format!(" by {u}")).unwrap_or_default();
                let detail = match a["type"].as_str() {
                    Some("note") => format!(": {}", a["data"]["text"].as_str().unwrap_or("")),
                    Some("assigned") => format!(" to {}", a["data"]["assigneeName"].as_str().or(a["data"]["assignee"].as_str()).unwrap_or("?")),
                    _ if a["data"].as_object().is_some_and(|o| !o.is_empty()) => format!(" {}", a["data"]),
                    _ => String::new(),
                };
                out += &format!("- {} {}{who}{detail}\n", a["dateCreated"].as_str().unwrap_or(""), a["type"].as_str().unwrap_or(""));
            }
            Ok(out)
        }
        "find_related_issues" => {
            let (org, issue) = resolve_issue(ctx, args).await?;
            let project = issue["project"]["slug"].as_str().unwrap_or("");
            let culprit = issue["culprit"].as_str().unwrap_or("");
            let ty = issue["metadata"]["type"].as_str().unwrap_or("");
            let all = ctx.get(&format!("/api/0/projects/{org}/{project}/issues/?query=&sort=freq&limit=100&statsPeriod=90d")).await?;
            let mut same_culprit = Vec::new();
            let mut same_type = Vec::new();
            for i in all.as_array().cloned().unwrap_or_default() {
                if i["id"] == issue["id"] {
                    continue;
                }
                if !culprit.is_empty() && i["culprit"].as_str() == Some(culprit) {
                    same_culprit.push(i);
                } else if !ty.is_empty() && i["metadata"]["type"].as_str() == Some(ty) {
                    same_type.push(i);
                }
            }
            let mut out = format!("Related to {} ({}):\n", issue["shortId"].as_str().unwrap_or(""), issue["title"].as_str().unwrap_or(""));
            out += &format!("\nSame culprit ({}):\n{}", if culprit.is_empty() { "none" } else { culprit }, issue_lines(&Value::Array(same_culprit)));
            out += &format!("\nSame exception type ({}):\n{}", if ty.is_empty() { "none" } else { ty }, issue_lines(&Value::Array(same_type)));
            Ok(out)
        }
        "get_usage" => {
            let (org, p) = ctx.project(project_arg).await?;
            let period = arg(args, "period").unwrap_or("14d");
            let rows = ctx.get(&format!("/api/0/projects/{org}/{p}/stats/?statsPeriod={}", enc(period))).await?;
            let mut by: std::collections::BTreeMap<(String, String), i64> = Default::default();
            let mut total = 0;
            for r in rows.as_array().cloned().unwrap_or_default() {
                let n = r["quantity"].as_i64().unwrap_or(0);
                total += n;
                *by.entry((r["outcome"].as_str().unwrap_or("").to_string(), r["reason"].as_str().unwrap_or("").to_string())).or_default() += n;
            }
            let mut lines: Vec<_> = by.into_iter().collect();
            lines.sort_by_key(|(_, n)| -n);
            let mut out = format!("Events of {org}/{p} in the last {period}: {total} reported\n");
            for ((outcome, reason), n) in lines {
                let what = match outcome.as_str() {
                    "accepted" => "stored",
                    "rate_limited" => "refused by this server's rate limits",
                    "filtered" => "dropped by a server filter",
                    "client_discard" => "discarded by the SDK before sending",
                    "invalid" => "invalid",
                    _ => "other",
                };
                out += &format!("- {n:>8}  {outcome}{} ({what})\n", if reason.is_empty() { String::new() } else { format!(" / {reason}") });
            }
            Ok(out)
        }
        "list_alert_rules" => {
            let (org, p) = ctx.project(project_arg).await?;
            let rules = ctx.get(&format!("/api/0/projects/{org}/{p}/alert-rules/")).await?;
            let list = rules.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                return Ok(format!("{org}/{p} has no alert rules."));
            }
            let mut out = format!("Alert rules of {org}/{p}:\n");
            for r in list {
                let conds: Vec<String> = r["conditions"].as_array().cloned().unwrap_or_default().iter().map(|c| c["type"].as_str().unwrap_or("").to_string()).collect();
                let dests: Vec<String> = r["actions"].as_array().cloned().unwrap_or_default().iter().map(|a| a["type"].as_str().unwrap_or("").to_string()).collect();
                let last = match &r["lastDelivery"] {
                    Value::Null => "never delivered".to_string(),
                    d => format!("last delivery {} ({})", if d["ok"] == json!(true) { "ok" } else { "failed" }, d["date"].as_str().unwrap_or("?")),
                };
                out += &format!("- {}{}: when {} → {}; {last}\n", r["name"].as_str().unwrap_or(""), if r["enabled"] == json!(false) { " (paused)" } else { "" }, conds.join(", "), dests.join(", "));
            }
            Ok(out)
        }
        "update_issue" => {
            let (org, issue) = resolve_issue(ctx, args).await?;
            let iid = issue["id"].as_str().unwrap_or("").to_string();
            let mut body = json!({});
            match arg(args, "status") {
                None => {}
                Some("resolved") => body["status"] = json!("resolved"),
                Some("resolved_next_release") => body["status"] = json!("resolvedInNextRelease"),
                Some("ignored") => {
                    body["status"] = json!("ignored");
                    body["substatus"] = json!("archived_until_escalating");
                }
                Some("unresolved") => body["status"] = json!("unresolved"),
                Some(other) => return Err(format!("status must be resolved, resolved_next_release, ignored or unresolved, not {other}")),
            }
            if let Some(a) = arg(args, "assignee") {
                body["assignedTo"] = match a {
                    "none" | "nobody" => json!(""),
                    "me" => {
                        let me = ctx.get("/api/0/users/me/").await.map_err(|_| "\"me\" needs a personal token".to_string())?;
                        json!(format!("user:{}", me["user"]["id"].as_str().unwrap_or("")))
                    }
                    other => json!(other),
                };
            }
            if let Some(p) = arg(args, "priority") {
                body["priority"] = json!(p);
            }
            if body.as_object().is_some_and(|o| o.is_empty()) {
                return Err("Nothing to change: pass status, assignee or priority.".into());
            }
            let after = ctx.api(Method::PUT, &format!("/api/0/organizations/{org}/issues/{iid}/"), Some(body)).await?;
            Ok(format!(
                "{} is now {}{}, priority {}, {}.",
                issue["shortId"].as_str().unwrap_or(""),
                after["status"].as_str().unwrap_or("?"),
                after["substatus"].as_str().map(|s| format!(" ({s})")).unwrap_or_default(),
                after["priority"].as_str().unwrap_or("?"),
                after["assignedTo"]["name"].as_str().map(|n| format!("assigned to {n}")).unwrap_or_else(|| "unassigned".into()),
            ))
        }
        "add_issue_comment" => {
            let (org, issue) = resolve_issue(ctx, args).await?;
            let text = arg(args, "text").ok_or("text is required")?;
            let note = ctx.api(Method::POST, &format!("/api/0/organizations/{org}/issues/{}/comments/", issue["id"].as_str().unwrap_or("")), Some(json!({"text": text}))).await?;
            Ok(format!("Comment {} added to {}.", note["id"].as_str().unwrap_or("?"), issue["shortId"].as_str().unwrap_or("")))
        }
        "link_issue" => {
            let (org, issue) = resolve_issue(ctx, args).await?;
            let url = arg(args, "url").ok_or("url is required")?;
            let mut body = json!({"url": url});
            if let Some(t) = arg(args, "title") {
                body["title"] = json!(t);
            }
            let link = ctx.api(Method::POST, &format!("/api/0/organizations/{org}/issues/{}/external-links/", issue["id"].as_str().unwrap_or("")), Some(body)).await?;
            Ok(format!("{} linked to {} ({}).", issue["shortId"].as_str().unwrap_or(""), link["displayName"].as_str().unwrap_or(""), link["url"].as_str().unwrap_or("")))
        }
        _ => Err(format!("Unknown tool {name}")),
    }
}

// ---- Text formatting -----------------------------------------------------------------------------

fn truncate_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    s.chars().take(n).collect::<String>() + "…"
}

fn pct(v: &Value) -> String {
    v.as_f64().map(|f| format!("{f:.2}%")).unwrap_or_else(|| "-".into())
}

fn health_line(version: &str, h: &Value) -> String {
    if h.is_null() || h["sessions"].as_i64().unwrap_or(0) == 0 {
        return format!("- {version}: no sessions\n");
    }
    format!(
        "- {version}: {} crash-free sessions, {} crash-free players ({} sessions, {} crashed, {} players)\n",
        pct(&h["crash_free_sessions"]), pct(&h["crash_free_users"]), h["sessions"], h["crashed"], h["users"],
    )
}

fn issue_lines(issues: &Value) -> String {
    let list = issues.as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return "(none)\n".into();
    }
    list.iter()
        .map(|i| {
            let mut flags = Vec::new();
            if i["isCrash"].as_bool() == Some(true) {
                flags.push("crash".to_string());
            }
            if let Some(s) = i["substatus"].as_str().filter(|s| matches!(*s, "new" | "regressed" | "escalating")) {
                flags.push(s.to_string());
            }
            if i["status"] != "unresolved" {
                flags.push(i["status"].as_str().unwrap_or("").to_string());
            }
            format!(
                "- {} [{}{}] {} — {} events, {} players, last seen {}{}{}\n",
                i["shortId"].as_str().unwrap_or(""),
                i["level"].as_str().unwrap_or(""),
                if flags.is_empty() { String::new() } else { format!(", {}", flags.join(", ")) },
                i["title"].as_str().unwrap_or(""),
                i["count"].as_str().unwrap_or("0"),
                i["userCount"],
                i["lastSeen"].as_str().unwrap_or("?"),
                i["culprit"].as_str().filter(|c| !c.is_empty()).map(|c| format!(", in {c}")).unwrap_or_default(),
                i["firstRelease"]["version"].as_str().map(|v| format!(", since {v}")).unwrap_or_default(),
            )
        })
        .collect()
}

fn issue_text(i: &Value) -> String {
    let mut out = format!("# {}: {}\n\n", i["shortId"].as_str().unwrap_or(""), i["title"].as_str().unwrap_or(""));
    let status = match (i["status"].as_str(), i["substatus"].as_str()) {
        (Some("unresolved"), Some(s)) => format!("unresolved ({s})"),
        (Some(s), _) => s.to_string(),
        _ => "?".into(),
    };
    out += &format!("- Status: {status}\n- Level: {}{}\n", i["level"].as_str().unwrap_or(""), if i["isCrash"].as_bool() == Some(true) { " (crash)" } else { "" });
    out += &format!(
        "- Priority: {}\n- Assignee: {}\n",
        i["priority"].as_str().unwrap_or("?"),
        i["assignedTo"]["name"].as_str().map(|n| format!("{n} ({})", i["assignedTo"]["email"].as_str().unwrap_or(""))).unwrap_or_else(|| "nobody".into())
    );
    if let Some(n) = i["numComments"].as_i64().filter(|n| *n > 0) {
        out += &format!("- Comments: {n} (get_issue_activity)\n");
    }
    for l in i["annotations"].as_array().into_iter().flatten() {
        out += &format!("- Linked: {} {}\n", l["displayName"].as_str().unwrap_or(""), l["url"].as_str().unwrap_or(""));
    }
    if let Some(c) = i["culprit"].as_str().filter(|c| !c.is_empty()) {
        out += &format!("- Culprit: {c}\n");
    }
    out += &format!("- Events: {}, players: {}\n", i["count"].as_str().unwrap_or("0"), i["userCount"]);
    out += &format!(
        "- First seen: {}{}\n- Last seen: {}{}\n",
        i["firstSeen"].as_str().unwrap_or("?"),
        i["firstRelease"]["version"].as_str().map(|v| format!(" in {v}")).unwrap_or_default(),
        i["lastSeen"].as_str().unwrap_or("?"),
        i["lastRelease"]["version"].as_str().map(|v| format!(" in {v}")).unwrap_or_default(),
    );
    let tags: Vec<String> = i["tags"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|t| !matches!(t["key"].as_str(), Some("level" | "user" | "mechanism" | "handled")))
        .map(|t| {
            let total = t["totalValues"].as_f64().unwrap_or(1.0).max(1.0);
            let vals: Vec<String> = t["topValues"].as_array().cloned().unwrap_or_default().iter().take(3)
                .map(|v| format!("{} {:.0}%", v["value"].as_str().unwrap_or(""), v["count"].as_f64().unwrap_or(0.0) / total * 100.0))
                .collect();
            format!("  - {}: {}", t["key"].as_str().unwrap_or(""), vals.join(", "))
        })
        .collect();
    if !tags.is_empty() {
        out += &format!("- Where it happens:\n{}\n", tags.join("\n"));
    }
    out
}

fn frame_line(f: &Value, n: usize) -> String {
    let func = f["function"].as_str().or(f["raw_function"].as_str());
    let module = f["module"].as_str().filter(|m| !m.is_empty());
    let name = match (module, func) {
        (Some(m), Some(fun)) if !fun.starts_with(m) && !f["package"].as_str().is_some_and(|p| p.contains(['/', '\\'])) => format!("{m}.{fun}"),
        (_, Some(fun)) => fun.to_string(),
        _ => f["instruction_addr"].as_str().unwrap_or("<unknown>").to_string(),
    };
    let loc = match (f["abs_path"].as_str().or(f["filename"].as_str()), f["lineno"].as_i64()) {
        (Some(p), Some(l)) => format!(" at {p}:{l}"),
        (Some(p), None) => format!(" at {p}"),
        _ => String::new(),
    };
    // A native image's file name, or a managed assembly's short name ("Assembly-CSharp, Version=…").
    let image = f["package"].as_str().map(|p| p.split(", ").next().unwrap_or(p)).map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p)).filter(|p| !p.is_empty());
    let img = image.map(|i| format!("  ({i})")).unwrap_or_default();
    format!("{n:>3}  {}{name}{loc}{img}\n", if f["in_app"].as_bool() == Some(true) { "[app] " } else { "" })
}

fn source_block(f: &Value) -> String {
    let Some(cur) = f["context_line"].as_str() else { return String::new() };
    let line = f["lineno"].as_i64().unwrap_or(0);
    let pre = f["pre_context"].as_array().cloned().unwrap_or_default();
    let post = f["post_context"].as_array().cloned().unwrap_or_default();
    let mut out = String::from("```\n");
    let first = line - pre.len() as i64;
    for (k, l) in pre.iter().enumerate() {
        out += &format!("  {:>5} | {}\n", first + k as i64, l.as_str().unwrap_or(""));
    }
    out += &format!("> {:>5} | {}\n", line, cur);
    for (k, l) in post.iter().enumerate() {
        out += &format!("  {:>5} | {}\n", line + 1 + k as i64, l.as_str().unwrap_or(""));
    }
    out + "```\n"
}

/// A stack trace, crashing frame first. In-app frames always show (the first with source gets
/// it printed); runs of other frames fold to a count unless `all` or there is no in-app frame.
fn stack_text(frames: &[Value], all: bool) -> String {
    let ordered: Vec<&Value> = frames.iter().rev().collect();
    let has_app = ordered.iter().any(|f| f["in_app"].as_bool() == Some(true));
    let mut out = String::new();
    let mut folded = 0usize;
    let mut source_shown = false;
    for (n, f) in ordered.iter().enumerate() {
        let app = f["in_app"].as_bool() == Some(true);
        if has_app && !all && !app && n != 0 {
            folded += 1;
            continue;
        }
        if folded > 0 {
            out += &format!("     … {folded} engine/system frame(s)\n");
            folded = 0;
        }
        out += &frame_line(f, n);
        if app && !source_shown && f["context_line"].is_string() {
            out += &source_block(f);
            source_shown = true;
        }
        if !has_app && !all && n >= 40 {
            out += &format!("     … {} more frame(s)\n", ordered.len() - n - 1);
            break;
        }
    }
    if folded > 0 {
        out += &format!("     … {folded} engine/system frame(s)\n");
    }
    out
}

fn event_text(e: &Value, all: bool) -> String {
    let entry = |t: &str| e["entries"].as_array().and_then(|es| es.iter().find(|x| x["type"] == t)).map(|x| x["data"].clone());
    let mut out = format!(
        "\n## Event {} ({})\n- Release: {}, environment: {}, platform: {}\n",
        e["eventID"].as_str().unwrap_or(""), e["dateCreated"].as_str().unwrap_or(""),
        e["release"]["version"].as_str().unwrap_or("-"), e["environment"].as_str().unwrap_or("-"), e["platform"].as_str().unwrap_or("-"),
    );
    if let Some(errs) = e["errors"].as_array().filter(|x| !x.is_empty()) {
        out += &format!("- Processing problems: {}\n", errs.iter().map(|x| x["type"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(", "));
    }
    let exceptions = entry("exception").and_then(|d| d["values"].as_array().cloned()).unwrap_or_default();
    for (k, x) in exceptions.iter().rev().enumerate() {
        out += &format!(
            "\n### {} {}: {}\n",
            if k == 0 { "Exception" } else { "Caused by" },
            x["type"].as_str().unwrap_or("Error"),
            x["value"].as_str().unwrap_or(""),
        );
        if let Some(m) = x["mechanism"]["type"].as_str() {
            out += &format!("Mechanism: {m}{}\n", match x["mechanism"]["handled"].as_bool() { Some(false) => ", unhandled", Some(true) => ", handled", None => "" });
        }
        if let Some(frames) = x["stacktrace"]["frames"].as_array().filter(|f| !f.is_empty()) {
            out += "```\n";
            let st = stack_text(frames, all);
            // Source blocks are nested fences; keep them readable inside the outer one.
            out += &st.replace("```\n", "");
            out += "```\n";
        }
    }
    if exceptions.is_empty()
        && let Some(m) = entry("message")
    {
        out += &format!("\n### Message\n{}\n", m["formatted"].as_str().or(m["message"].as_str()).unwrap_or(""));
    }
    let threads = entry("threads").and_then(|d| d["values"].as_array().cloned()).unwrap_or_default();
    let with_frames: Vec<&Value> = threads.iter().filter(|t| t["stacktrace"]["frames"].as_array().is_some_and(|f| !f.is_empty())).collect();
    if exceptions.is_empty() && with_frames.len() == 1 {
        out += &format!("\n### Stack trace\n```\n{}```\n", stack_text(with_frames[0]["stacktrace"]["frames"].as_array().unwrap(), all).replace("```\n", ""));
    } else if !with_frames.is_empty() {
        out += &format!("\n{} other thread(s) with stacks{}.\n", with_frames.len(), if all { "" } else { "; call again with all_frames to see them" });
        if all {
            for t in &with_frames {
                out += &format!("\n#### Thread {} {}{}\n```\n{}```\n", t["id"], t["name"].as_str().unwrap_or(""), if t["crashed"].as_bool() == Some(true) { " (crashed)" } else { "" },
                    stack_text(t["stacktrace"]["frames"].as_array().unwrap(), true).replace("```\n", ""));
            }
        }
    }
    if let Some(crumbs) = entry("breadcrumbs").and_then(|d| d["values"].as_array().cloned()).filter(|c| !c.is_empty()) {
        out += &format!("\n### Breadcrumbs (last {} of {})\n", crumbs.len().min(15), crumbs.len());
        for c in crumbs.iter().skip(crumbs.len().saturating_sub(15)) {
            let msg = c["message"].as_str().map(str::to_string).unwrap_or_else(|| c["data"].to_string());
            out += &format!("- {} [{}] {}: {}\n", c["timestamp"].as_str().map(str::to_string).unwrap_or_else(|| c["timestamp"].to_string()), c["level"].as_str().unwrap_or("info"), c["category"].as_str().or(c["type"].as_str()).unwrap_or("default"), msg);
        }
    }
    // The game's own diagnostics (`SentrySdk.ConfigureScope(s => s.SetExtra(...))`); JSON strings
    // are expanded so the model reads fields, not escaped text.
    if let Some(extra) = e["extra"].as_object().filter(|x| !x.is_empty()) {
        out += "\n### Additional data\n";
        for (k, v) in extra.iter().take(30) {
            let shown = match v.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()).filter(|p| p.is_object() || p.is_array()) {
                Some(parsed) => parsed.to_string(),
                None => v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()),
            };
            out += &format!("- {k}: {}\n", truncate_chars(&shown, 1200));
        }
    }
    if let Some(ctx) = e["contexts"].as_object() {
        let mut lines = Vec::new();
        for key in ["os", "device", "gpu", "app", "unity", "runtime"] {
            if let Some(c) = ctx.get(key).and_then(Value::as_object) {
                let vals: Vec<String> = c.iter().filter(|(k, v)| *k != "type" && (v.is_string() || v.is_number() || v.is_boolean())).take(8)
                    .map(|(k, v)| format!("{k}={}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect();
                if !vals.is_empty() {
                    lines.push(format!("- {key}: {}", vals.join(", ")));
                }
            }
        }
        if !lines.is_empty() {
            out += &format!("\n### Context\n{}\n", lines.join("\n"));
        }
    }
    if let Some(atts) = e["attachments"].as_array().filter(|a| !a.is_empty()) {
        out += &format!("\nAttachments: {}\n", atts.iter().map(|a| format!("{} ({} bytes)", a["name"].as_str().unwrap_or(""), a["size"])).collect::<Vec<_>>().join(", "));
    }
    out
}

// ---- stdio bridge --------------------------------------------------------------------------------

/// `flightbox mcp`: speaks MCP over stdio (one JSON-RPC message per line, as the stdio transport
/// defines) and forwards each message to a flightbox server's `/mcp`. For clients that only run
/// local commands. Nothing but protocol messages is written to stdout.
pub async fn stdio_bridge(base_url: &str, token: &str) -> anyhow::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let endpoint = format!("{}/mcp", base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder().user_agent(concat!("flightbox-mcp/", env!("CARGO_PKG_VERSION"))).build()?;
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    let mut version: Option<String> = None;
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err = rpc_error(&Value::Null, -32700, &format!("Parse error: {e}"), None);
                stdout.write_all(format!("{err}\n").as_bytes()).await?;
                stdout.flush().await?;
                continue;
            }
        };
        let id = msg.get("id").cloned();
        let msg_version = msg.pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion").and_then(Value::as_str).map(str::to_string);
        let mut req = client
            .post(&endpoint)
            .bearer_auth(token)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .body(line.clone());
        if let Some(v) = msg_version.as_ref().or(version.as_ref()) {
            req = req.header("mcp-protocol-version", v);
        }
        let answer = match req.send().await {
            Ok(resp) if resp.status() == reqwest::StatusCode::ACCEPTED => None,
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                match serde_json::from_str::<Value>(&text) {
                    Ok(v) => Some(v),
                    Err(_) => id.as_ref().map(|i| rpc_error(i, -32603, &format!("flightbox answered HTTP {}: {}", status.as_u16(), text.chars().take(200).collect::<String>()), None)),
                }
            }
            Err(e) => id.as_ref().map(|i| rpc_error(i, -32603, &format!("cannot reach {endpoint}: {}", e.without_url()), None)),
        };
        if msg.get("method").and_then(Value::as_str) == Some("initialize")
            && let Some(v) = answer.as_ref().and_then(|a| a.pointer("/result/protocolVersion")).and_then(Value::as_str)
        {
            version = Some(v.to_string());
        }
        if let Some(a) = answer
            && id.is_some()
        {
            stdout.write_all(format!("{a}\n").as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_system_frames_and_prints_source() {
        let frames = vec![
            json!({"function": "InvokeMethod", "module": "UnityEngine.SetupCoroutine", "package": "UnityEngine.CoreModule", "in_app": false}),
            json!({"function": "Update", "module": "CrashLab", "filename": "CrashLab.cs", "abs_path": "/crashlab/Assets/CrashLab.cs", "lineno": 59, "in_app": true,
                   "pre_context": ["void Update() {"], "context_line": "    inventory.CountItems();", "post_context": ["}"]}),
            json!({"function": "CountItems", "module": "Inventory", "filename": "Inventory.cs", "abs_path": "/crashlab/Assets/Inventory.cs", "lineno": 19, "in_app": true}),
            json!({"function": "Throw", "module": "System.ThrowHelper", "package": "mscorlib", "in_app": false}),
        ];
        let t = stack_text(&frames, false);
        assert_eq!(
            t,
            "  0  System.ThrowHelper.Throw  (mscorlib)\n  1  [app] Inventory.CountItems at /crashlab/Assets/Inventory.cs:19\n  2  [app] CrashLab.Update at /crashlab/Assets/CrashLab.cs:59\n```\n     58 | void Update() {\n>    59 |     inventory.CountItems();\n     60 | }\n```\n     … 1 engine/system frame(s)\n"
        );
        assert!(stack_text(&frames, true).contains("UnityEngine.SetupCoroutine.InvokeMethod"));
    }

    #[test]
    fn native_frames_keep_image_and_address() {
        let frames = vec![
            json!({"function": "PlayerMain", "package": "C:\\Game\\UnityPlayer.dll", "instruction_addr": "0x1"}),
            json!({"instruction_addr": "0x6fffff3fcf77", "package": "C:\\windows\\system32\\kernelbase.dll"}),
        ];
        let t = stack_text(&frames, false);
        assert_eq!(t, "  0  0x6fffff3fcf77  (kernelbase.dll)\n  1  PlayerMain  (UnityPlayer.dll)\n");
    }

    #[test]
    fn origin_rules() {
        let mut h = HeaderMap::new();
        assert!(origin_ok(&h, None), "non-browser clients send no Origin");
        h.insert(header::ORIGIN, HeaderValue::from_static("https://evil.example"));
        h.insert(header::HOST, HeaderValue::from_static("crash.example.com"));
        assert!(!origin_ok(&h, Some("https://crash.example.com")));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://crash.example.com"));
        assert!(origin_ok(&h, Some("https://crash.example.com/")));
        assert!(origin_ok(&h, None), "same host without a configured URL");
    }
}
