//! Suspect commits, as Sentry's release-based strategy finds them (src/sentry/utils/committers.py):
//! the commits of the issue's first release and the four before it, matched to the event's in-app
//! frames by how many trailing path segments a changed file shares with the frame's path. The
//! closest matches win; authors are ranked by the frames their commits touch (5 points for the
//! first, 4 for the next, ...).
//!
//! One difference: Sentry matches on a frame's `filename` first, which for Unity's C# frames is a
//! bare file name that its own rules then refuse to match; here the full `abs_path` is used when
//! there is one (`/game/Assets/Scripts/Inventory.cs` against `Assets/Scripts/Inventory.cs`).

use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::db::unpack;
use crate::server::{ApiError, AppState};

use super::{Caller, project};

pub fn router() -> Router<AppState> {
    Router::new().route("/api/0/projects/{org}/{project}/events/{event_id}/committers/", get(committers))
}

fn tokens(path: &str) -> Vec<String> {
    let sep = if path.contains('/') { '/' } else if path.contains('\\') { '\\' } else { return vec![path.to_lowercase()] };
    path.split(sep).filter(|s| !s.is_empty()).rev().map(str::to_lowercase).collect()
}

/// Trailing path segments two paths share (score_path_match_length).
pub fn score(a: &str, b: &str) -> usize {
    tokens(a).iter().zip(tokens(b).iter()).take_while(|(x, y)| x == y).count()
}

#[derive(Debug, Clone)]
pub struct Commit {
    pub id: String,
    pub repository: Option<String>,
    pub author_name: Option<String>,
    pub author_email: Option<String>,
    pub message: Option<String>,
    pub timestamp: Option<String>,
    pub files: Vec<String>,
}

/// For each frame path, the commits whose changed files match it best (_match_commits_paths).
pub fn match_paths<'a>(commits: &'a [Commit], path: &str) -> Vec<(&'a Commit, usize)> {
    let mut best = 1;
    let mut out: Vec<(&Commit, usize)> = Vec::new();
    for c in commits {
        for f in &c.files {
            let s = score(f, path);
            if s > best {
                best = s;
                out.clear();
            }
            // A one-segment match only counts for a one-segment file name.
            if s == best && !(s == 1 && tokens(f).len() > 1) && !out.iter().any(|(x, _)| x.id == c.id) {
                out.push((c, s));
            }
        }
    }
    out
}

/// In-app frames, innermost last, up to 25 (all frames when none is in-app).
fn frame_paths(event: &Value) -> Vec<String> {
    let mut frames: Vec<&Value> = Vec::new();
    for e in event.pointer("/exception/values").and_then(Value::as_array).into_iter().flatten() {
        frames.extend(e.pointer("/stacktrace/frames").and_then(Value::as_array).into_iter().flatten());
    }
    if frames.is_empty() {
        for t in event.pointer("/threads/values").and_then(Value::as_array).into_iter().flatten() {
            if t.get("crashed").and_then(Value::as_bool) == Some(true) || t.get("current").and_then(Value::as_bool) == Some(true) {
                frames.extend(t.pointer("/stacktrace/frames").and_then(Value::as_array).into_iter().flatten());
            }
        }
    }
    let app: Vec<&&Value> = frames.iter().filter(|f| f.get("in_app").and_then(Value::as_bool) == Some(true)).collect();
    let chosen: Vec<&Value> = if app.is_empty() { frames.clone() } else { app.into_iter().copied().collect() };
    let start = chosen.len().saturating_sub(25);
    chosen[start..]
        .iter()
        .filter_map(|f| f.get("abs_path").or_else(|| f.get("filename")).and_then(Value::as_str).map(String::from))
        .collect()
}

/// The commits of a release and the four before it (get_previous_releases with limit 5).
fn release_commits(c: &Connection, project_id: i64, version: &str) -> rusqlite::Result<Vec<Commit>> {
    let mut st = c.prepare(
        "SELECT r.id FROM releases r JOIN release_projects rp ON rp.release_id = r.id
         WHERE rp.project_id = ?1 AND COALESCE(r.date_released, r.date_created) <= (
             SELECT COALESCE(r2.date_released, r2.date_created) FROM releases r2 JOIN release_projects rp2 ON rp2.release_id = r2.id
             WHERE rp2.project_id = ?1 AND r2.version = ?2)
         ORDER BY COALESCE(r.date_released, r.date_created) DESC, r.id DESC LIMIT 5",
    )?;
    let releases: Vec<i64> = st.query_map(params![project_id, version], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let mut out: Vec<Commit> = Vec::new();
    for rid in releases {
        let mut st = c.prepare(
            "SELECT idx, commit_id, repository, author_name, author_email, message, timestamp FROM release_commits WHERE release_id = ? ORDER BY idx",
        )?;
        let rows: Vec<(i64, Commit)> = st
            .query_map([rid], |r| {
                Ok((
                    r.get(0)?,
                    Commit { id: r.get(1)?, repository: r.get(2)?, author_name: r.get(3)?, author_email: r.get(4)?, message: r.get(5)?, timestamp: r.get(6)?, files: vec![] },
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (idx, mut cm) in rows {
            if out.iter().any(|x| x.id == cm.id) {
                continue;
            }
            let mut fs = c.prepare_cached("SELECT path FROM release_commit_files WHERE release_id = ? AND idx = ?")?;
            cm.files = fs.query_map(params![rid, idx], |r| r.get(0))?.collect::<Result<_, _>>()?;
            out.push(cm);
        }
    }
    Ok(out)
}

/// The suspect committers for an event, Sentry's response shape.
pub fn suspects(c: &Connection, project_id: i64, issue_id: i64, event: &Value) -> rusqlite::Result<Value> {
    let first_release: Option<String> = c.query_row("SELECT first_release FROM issues WHERE id = ?", [issue_id], |r| r.get(0)).optional()?.flatten();
    let Some(version) = first_release else { return Ok(json!([])) };
    let commits = release_commits(c, project_id, &version)?;
    if commits.is_empty() {
        return Ok(json!([]));
    }
    // Innermost frames weigh most: walk from the crash outwards.
    let paths: Vec<String> = frame_paths(event).into_iter().rev().collect();
    let mut points: Vec<(String, usize)> = Vec::new(); // author key -> score
    let mut by_author: Vec<(String, Value, Vec<Value>)> = Vec::new();
    let mut limit = 5usize;
    for path in &paths {
        for (cm, s) in match_paths(&commits, path) {
            let key = cm.author_email.clone().or_else(|| cm.author_name.clone()).unwrap_or_else(|| "unknown".into());
            if limit > 0 {
                match points.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, p)) => *p += limit,
                    None => points.push((key.clone(), limit)),
                }
                limit -= 1;
            }
            let commit = json!({
                "id": cm.id,
                "message": cm.message,
                "dateCreated": cm.timestamp,
                "repository": cm.repository.as_ref().map(|r| json!({"name": r})),
                "score": s,
                "suspectCommitType": "via commit in release",
                "files": cm.files.iter().filter(|f| score(f, path) == s).collect::<Vec<_>>(),
                "frame": path,
            });
            match by_author.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, _, list)) => {
                    if !list.iter().any(|x| x["id"] == commit["id"]) {
                        list.push(commit);
                    }
                }
                None => {
                    let user: Option<(i64, String)> = match &cm.author_email {
                        Some(e) => c.query_row("SELECT id, name FROM users WHERE lower(email) = lower(?)", [e], |r| Ok((r.get(0)?, r.get(1)?))).optional()?,
                        None => None,
                    };
                    let author = json!({
                        "name": user.as_ref().map(|u| u.1.clone()).or_else(|| cm.author_name.clone()),
                        "email": cm.author_email,
                        "id": user.as_ref().map(|u| u.0.to_string()),
                    });
                    by_author.push((key, author, vec![commit]));
                }
            }
        }
    }
    // Highest score first.
    by_author.sort_by_key(|(k, _, _)| std::cmp::Reverse(points.iter().find(|(p, _)| p == k).map(|(_, s)| *s).unwrap_or(0)));
    Ok(Value::Array(by_author.into_iter().map(|(_, author, commits)| json!({"author": author, "commits": commits})).collect()))
}

async fn committers(State(app): State<AppState>, caller: Caller, Path((org, slug, event_id)): Path<(String, String, String)>) -> Result<Json<Value>, ApiError> {
    caller.require("event:read")?;
    let p = project(&app, &caller, &org, &slug).await?;
    let pid = p.id;
    let eid = event_id.replace('-', "").to_lowercase();
    let v = app
        .db
        .call(move |c| {
            let row: Option<(Option<i64>, Vec<u8>)> = c
                .query_row("SELECT issue_id, data FROM events WHERE project_id = ? AND event_id = ?", params![pid, eid], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((Some(issue), data)) = row else { return Ok(None) };
            Ok(Some(suspects(c, pid, issue, &unpack(&data)?)?))
        })
        .await?
        .ok_or_else(|| ApiError::not_found("event not found"))?;
    Ok(Json(json!({"committers": v})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(id: &str, files: &[&str]) -> Commit {
        Commit { id: id.into(), repository: None, author_name: None, author_email: None, message: None, timestamp: None, files: files.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn scores_like_sentry() {
        assert_eq!(score("Assets/Scripts/Inventory.cs", "/korkuevi/Assets/Scripts/Inventory.cs"), 3);
        assert_eq!(score("Assets\\Scripts\\Inventory.cs", "/game/Assets/scripts/inventory.cs"), 3, "each side keeps its own separator; case does not matter");
        assert_eq!(score("src/a.cs", "lib/a.cs"), 1);
        let cs = [commit("a", &["Assets/Scripts/Inventory.cs"]), commit("b", &["Assets/Other/Inventory.cs"]), commit("c", &["Inventory.cs"]), commit("d", &["Assets/Scripts/Shop.cs"])];
        let m = match_paths(&cs, "/korkuevi/Assets/Scripts/Inventory.cs");
        assert_eq!(m.iter().map(|(c, s)| (c.id.as_str(), *s)).collect::<Vec<_>>(), [("a", 3)], "the longest match wins");
        let only_name = match_paths(&cs, "Inventory.cs");
        assert_eq!(only_name.iter().map(|(c, _)| c.id.as_str()).collect::<Vec<_>>(), ["c"], "a bare name matches only a bare name");
    }
}
