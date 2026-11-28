//! Debug file upload as `sentry-cli debug-files upload` does it (chunked):
//!
//! 1. `GET  /api/0/organizations/{org}/chunk-upload/`: upload options (chunk size, URL…);
//! 2. `POST /api/0/projects/{org}/{project}/files/difs/assemble/` with `{checksum: {name, chunks,
//!    debug_id}}`: answers per file `ok` / `not_found` + `missingChunks` / `error`;
//! 3. `POST .../chunk-upload/` multipart, one part per chunk named by its SHA-1 (`file` or
//!    `file_gzip`);
//! 4. assemble again (and poll with `--wait`) until every file is `ok` or `error`.
//!
//! Shapes from sentry-cli (`src/api/data_types/chunking/`) and Sentry
//! (`src/sentry/api/endpoints/chunk.py`, `debug_files.py`). Files are assembled synchronously in
//! the assemble request; an uploaded debug id triggers reprocessing of events that waited for it.

use std::io::Read;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};

use crate::db::now_s;
use crate::server::{ApiError, AppState};

use super::{Caller, base_url, iso, project};

pub const CHUNK_SIZE: usize = 8 * 1024 * 1024;
const MAX_FILE_SIZE: u64 = 4 * 1024 * 1024 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/0/organizations/{org}/chunk-upload/", get(chunk_options).post(chunk_upload))
        .route("/api/0/projects/{org}/{project}/files/difs/assemble/", post(assemble))
        .route("/api/0/projects/{org}/{project}/files/dsyms/", get(list_difs).delete(delete_dif))
}

async fn chunk_options(
    State(app): State<AppState>,
    caller: Caller,
    Path(org): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    super::org_id(&app, &caller, &org).await?;
    Ok(Json(json!({
        "url": format!("{}/api/0/organizations/{org}/chunk-upload/", base_url(&app, &headers)),
        "chunkSize": CHUNK_SIZE,
        "chunksPerRequest": 64,
        "maxFileSize": MAX_FILE_SIZE,
        "maxRequestSize": 32 * 1024 * 1024,
        "concurrency": 4,
        "hashAlgorithm": "sha1",
        "compression": ["gzip"],
        "maxWait": 60,
        "accept": ["debug_files", "release_files", "pdbs", "portablepdbs", "sources", "bcsymbolmaps", "il2cpp", "artifact_bundles", "proguard"],
    })))
}

fn chunks_dir(app: &AppState) -> std::path::PathBuf {
    app.config.data_dir.join("chunks")
}

fn valid_checksum(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

async fn chunk_upload(
    State(app): State<AppState>,
    caller: Caller,
    Path(org): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    super::org_id(&app, &caller, &org).await?;
    caller.require("project:write").or_else(|_| caller.require("project:releases"))?;
    let ct = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let boundary = multer::parse_boundary(&ct).map_err(ApiError::bad_request)?;
    let stream = futures_util::stream::once(async move { Ok::<_, std::io::Error>(body) });
    let mut mp = multer::Multipart::new(stream, boundary);
    let dir = chunks_dir(&app);
    tokio::fs::create_dir_all(&dir).await.map_err(anyhow::Error::from)?;
    let mut n = 0;
    while let Some(field) = mp.next_field().await.map_err(ApiError::bad_request)? {
        let name = field.name().unwrap_or("").to_string();
        let checksum = field.file_name().unwrap_or("").to_lowercase();
        let data = field.bytes().await.map_err(ApiError::bad_request)?;
        let data = match name.as_str() {
            "file" => data.to_vec(),
            "file_gzip" => {
                let mut out = Vec::new();
                flate2::read::GzDecoder::new(&data[..])
                    .take(CHUNK_SIZE as u64 * 2)
                    .read_to_end(&mut out)
                    .map_err(ApiError::bad_request)?;
                out
            }
            _ => continue,
        };
        if !valid_checksum(&checksum) {
            return Err(ApiError::bad_request("chunk name is not a SHA-1"));
        }
        if hex::encode(Sha1::digest(&data)) != checksum {
            return Err(ApiError::bad_request(format!("checksum mismatch for chunk {checksum}")));
        }
        tokio::fs::write(dir.join(&checksum), &data).await.map_err(anyhow::Error::from)?;
        n += 1;
    }
    tracing::debug!(chunks = n, "chunks uploaded");
    Ok(StatusCode::OK.into_response())
}

#[derive(Deserialize)]
struct AssembleFile {
    name: String,
    #[serde(default)]
    chunks: Vec<String>,
    #[serde(default)]
    debug_id: Option<String>,
}

fn dif_json(info: &crate::difs::DifInfo, checksum: &str, name: &str, id: i64) -> Value {
    json!({
        "id": id.to_string(),
        "uuid": info.debug_id,
        "debugId": info.debug_id,
        "codeId": info.code_id,
        "cpuName": info.arch,
        "objectName": name,
        "symbolType": info.file_format,
        "headers": {"Content-Type": "application/octet-stream"},
        "size": 0,
        "sha1": checksum,
        "dateCreated": iso(now_s()),
        // An IL2CPP mapping has no object kind: an empty `data`, as Sentry serializes a debug file
        // without one (sentry-cli only knows symbolic's kinds: dbg, src, ...).
        "data": if info.kind == "il2cpp" { json!({}) } else { json!({"type": info.kind, "features": info.features}) },
    })
}

async fn assemble(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Json(req): Json<Map<String, Value>>,
) -> Result<Json<Value>, ApiError> {
    let project = project(&app, &caller, &org, &slug).await?;
    caller.require("project:write").or_else(|_| caller.require("project:releases"))?;
    let mut out = Map::new();
    for (checksum, file) in req {
        let checksum = checksum.to_lowercase();
        let file: AssembleFile = serde_json::from_value(file).map_err(ApiError::bad_request)?;
        let resp = assemble_one(&app, project.id, &checksum, file).await?;
        out.insert(checksum, resp);
    }
    Ok(Json(Value::Object(out)))
}

async fn assemble_one(app: &AppState, project_id: i64, checksum: &str, file: AssembleFile) -> Result<Value, ApiError> {
    if !valid_checksum(checksum) || file.chunks.iter().any(|c| !valid_checksum(c)) {
        return Ok(json!({"state": "error", "missingChunks": [], "detail": "invalid checksum"}));
    }
    // Already assembled (same file uploaded before)?
    let cs = checksum.to_string();
    if let Some((state, detail, result)) = app
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT state, detail, result FROM assemble_status WHERE project_id = ? AND checksum = ?",
                params![project_id, cs],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)),
            )
            .optional()?)
        })
        .await?
        && state == "ok"
    {
        let dif = result.and_then(|r| serde_json::from_str::<Value>(&r).ok()).unwrap_or(Value::Null);
        return Ok(json!({"state": state, "missingChunks": [], "detail": detail, "dif": dif}));
    }
    if file.chunks.is_empty() {
        return Ok(json!({"state": "not_found", "missingChunks": []}));
    }
    let dir = chunks_dir(app);
    let missing: Vec<String> = file.chunks.iter().filter(|c| !dir.join(c.to_lowercase()).exists()).map(|c| c.to_lowercase()).collect();
    if !missing.is_empty() {
        return Ok(json!({"state": "not_found", "missingChunks": missing}));
    }

    // An IL2CPP line mapping belongs to an object already uploaded with the same debug id: its
    // format decides the folder Symbolicator looks in.
    let il2cpp_ids: Vec<String> = match file.debug_id.clone() {
        Some(did) => {
            let rows: Vec<(String, Option<String>)> = app
                .db
                .call(move |c| {
                    let mut st = c.prepare("SELECT file_format, code_id FROM difs WHERE lower(debug_id) = lower(?)")?;
                    Ok(st.query_map([did], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
                })
                .await?;
            let parsed: Option<symbolic::common::DebugId> = file.debug_id.as_deref().and_then(|d| d.parse().ok());
            let breakpad = parsed.map(|d| d.breakpad().to_string().to_lowercase());
            let uuid = parsed.map(|d| d.uuid().as_simple().to_string());
            let mut ids = Vec::new();
            for (fmt, code) in &rows {
                match fmt.as_str() {
                    "pe" | "pdb" | "portablepdb" => ids.extend(breakpad.clone()),
                    "macho" => ids.extend(code.clone().or(uuid.clone())),
                    "elf" => ids.extend(code.clone()),
                    _ => {}
                }
            }
            if ids.is_empty() {
                // Not seen yet: both forms a debug id can take.
                ids.extend(breakpad);
                ids.extend(uuid);
            }
            ids.sort();
            ids.dedup();
            ids
        }
        None => vec![],
    };

    // Assemble, verify and store.
    let processor = app.processor.clone();
    let requested = file.debug_id.clone();
    let chunks: Vec<String> = file.chunks.iter().map(|c| c.to_lowercase()).collect();
    let name = file.name.clone();
    let expected = checksum.to_string();
    let result = tokio::task::spawn_blocking(move || -> Result<Vec<crate::difs::DifInfo>, String> {
        let mut data = Vec::new();
        for c in &chunks {
            data.extend(std::fs::read(dir.join(c)).map_err(|e| e.to_string())?);
        }
        if hex::encode(Sha1::digest(&data)) != expected {
            return Err("assembled file does not match its checksum".into());
        }
        let infos = if data.starts_with(b"{") {
            let did = requested.as_deref().ok_or("an il2cpp line mapping needs the debug id it belongs to")?;
            processor.store.store_il2cpp(&data, did, Some(&name), &il2cpp_ids).map_err(|e| e.to_string())?
        } else {
            processor.store.store(&data, Some(&name)).map_err(|e| e.to_string())?
        };
        for c in &chunks {
            let _ = std::fs::remove_file(dir.join(c));
        }
        Ok(infos)
    })
    .await
    .map_err(anyhow::Error::from)?;

    let cs = checksum.to_string();
    let name = file.name.clone();
    let requested_id = file.debug_id.clone();
    let response = match result {
        Ok(infos) => {
            let size = infos.len();
            let infos2 = infos.clone();
            let (cs2, name2) = (cs.clone(), name.clone());
            let ids = app
                .db
                .call(move |c| {
                    let mut ids = Vec::new();
                    for i in &infos2 {
                        c.execute(
                            "INSERT INTO difs (project_id, debug_id, code_id, object_name, cpu_name, file_format, kind, features, path, size, checksum, created_at)
                             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?)
                             ON CONFLICT (project_id, path) DO UPDATE SET checksum = excluded.checksum, object_name = excluded.object_name, created_at = excluded.created_at",
                            params![project_id, i.debug_id, i.code_id, name2, i.arch, i.file_format, i.kind, i.features.join(" "), i.path, cs2, now_s()],
                        )?;
                        ids.push(c.query_row("SELECT id FROM difs WHERE project_id = ? AND path = ?", params![project_id, i.path], |r| r.get::<_, i64>(0))?);
                    }
                    Ok(ids)
                })
                .await?;
            // Pick the object matching the requested debug id for the response, else the first.
            let idx = requested_id
                .as_deref()
                .and_then(|r| infos.iter().position(|i| i.debug_id.eq_ignore_ascii_case(r)))
                .unwrap_or(0);
            let dif = dif_json(&infos[idx], &cs, &name, ids[idx]);
            for i in &infos {
                app.processor.ppdb.forget(&i.debug_id.parse().unwrap_or_default());
                let n = crate::reprocess::schedule_for_debug_id(app, project_id, &i.debug_id).await?;
                if n > 0 {
                    tracing::info!(debug_id = %i.debug_id, events = n, "reprocessing events that waited for this debug file");
                }
            }
            tracing::info!(name = %name, objects = size, "debug file stored");
            json!({"state": "ok", "missingChunks": [], "detail": null, "dif": dif})
        }
        Err(e) => json!({"state": "error", "missingChunks": [], "detail": e}),
    };
    let (state, detail, result) = (
        response["state"].as_str().unwrap_or("error").to_string(),
        response["detail"].as_str().map(str::to_string),
        response.get("dif").map(|d| d.to_string()),
    );
    app.db
        .call(move |c| {
            c.execute(
                "INSERT INTO assemble_status (project_id, checksum, state, detail, result, updated_at) VALUES (?, ?, ?, ?, ?, ?)
                 ON CONFLICT (project_id, checksum) DO UPDATE SET state = excluded.state, detail = excluded.detail, result = excluded.result, updated_at = excluded.updated_at",
                params![project_id, cs, state, detail, result, now_s()],
            )?;
            Ok(())
        })
        .await?;
    Ok(response)
}

#[derive(Deserialize)]
struct ListQuery {
    query: Option<String>,
    id: Option<String>,
}

async fn list_difs(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let project = project(&app, &caller, &org, &slug).await?;
    let pid = project.id;
    let query = q.query.unwrap_or_default().to_lowercase();
    let rows = app
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT id, debug_id, code_id, object_name, cpu_name, file_format, kind, features, checksum, created_at FROM difs
                 WHERE project_id = ? AND (? = '' OR lower(debug_id) LIKE '%' || ? || '%' OR lower(object_name) LIKE '%' || ? || '%')
                 ORDER BY created_at DESC LIMIT 500",
            )?;
            let rows = st
                .query_map(params![pid, query, query, query], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?.to_string(),
                        "uuid": r.get::<_, String>(1)?,
                        "debugId": r.get::<_, String>(1)?,
                        "codeId": r.get::<_, Option<String>>(2)?,
                        "objectName": r.get::<_, Option<String>>(3)?,
                        "cpuName": r.get::<_, Option<String>>(4)?,
                        "symbolType": r.get::<_, String>(5)?,
                        "data": {"type": r.get::<_, String>(6)?, "features": r.get::<_, String>(7)?.split_whitespace().collect::<Vec<_>>()},
                        "sha1": r.get::<_, String>(8)?,
                        "dateCreated": iso(r.get::<_, i64>(9)?),
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(Value::Array(rows)))
}

async fn delete_dif(
    State(app): State<AppState>,
    caller: Caller,
    Path((org, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Response, ApiError> {
    let project = project(&app, &caller, &org, &slug).await?;
    caller.require("project:write")?;
    let id: i64 = q.id.and_then(|i| i.parse().ok()).ok_or_else(|| ApiError::bad_request("id is required"))?;
    let pid = project.id;
    let root = app.processor.store.root().to_path_buf();
    let path: Option<String> = app
        .db
        .call(move |c| {
            let p = c.query_row("SELECT path FROM difs WHERE id = ? AND project_id = ?", params![id, pid], |r| r.get::<_, String>(0)).optional()?;
            c.execute("DELETE FROM difs WHERE id = ? AND project_id = ?", params![id, pid])?;
            Ok(p)
        })
        .await?;
    match path {
        Some(p) => {
            let _ = tokio::fs::remove_file(root.join(&p)).await;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        None => Err(ApiError::not_found("debug file not found")),
    }
}
