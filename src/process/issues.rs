//! Saving an event: find or create its issue by grouping hash, apply issue state rules
//! (regression, ignore conditions), update counters, users, tags and the release.
//!
//! State rules follow Sentry (`src/sentry/event_manager.py` `_handle_regression`,
//! `src/sentry/models/group.py`): a resolved issue that gets a new event reopens as `regressed`,
//! unless it was resolved *in a release* and the event comes from an older release; an ignored
//! issue reopens when its time, count or user-count condition is met.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::db::{now_s, pack};
use crate::grouping::GroupingResult;

use super::normalize::EventSummary;

pub struct EventToSave<'a> {
    pub project_id: i64,
    pub org_id: i64,
    pub event_id: &'a str,
    pub event: &'a Value,
    pub timestamp_ms: i64,
    pub received_ms: i64,
    pub grouping: &'a GroupingResult,
    pub summary: &'a EventSummary,
    pub tags: &'a [(String, String)],
    pub user_key: Option<&'a str>,
    pub is_crash: bool,
    pub missing_debug_ids: &'a [String],
}

#[derive(Debug, Clone, PartialEq)]
pub struct SaveOutcome {
    pub issue_id: i64,
    pub short_id: i64,
    pub event_row_id: i64,
    pub is_new_issue: bool,
    pub is_regression: bool,
    pub unignored: bool,
    pub duplicate: bool,
    pub level: String,
}

fn level_rank(l: &str) -> i32 {
    match l {
        "fatal" => 5,
        "error" => 4,
        "warning" => 3,
        "info" => 2,
        "debug" => 1,
        _ => 0,
    }
}

/// Ensures a release row exists for `version` and links it to the project; returns its id.
pub fn ensure_release(conn: &Connection, org_id: i64, project_id: i64, version: &str, ts_ms: i64) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO releases (org_id, version, date_created) VALUES (?, ?, ?) ON CONFLICT (org_id, version) DO NOTHING",
        params![org_id, version, now_s()],
    )?;
    let id: i64 = conn.query_row("SELECT id FROM releases WHERE org_id = ? AND version = ?", params![org_id, version], |r| r.get(0))?;
    conn.execute(
        "INSERT INTO release_projects (release_id, project_id, first_event, last_event) VALUES (?, ?, ?, ?)
         ON CONFLICT (release_id, project_id) DO UPDATE SET
           first_event = MIN(COALESCE(first_event, excluded.first_event), excluded.first_event),
           last_event = MAX(COALESCE(last_event, excluded.last_event), excluded.last_event)",
        params![id, project_id, ts_ms / 1000, ts_ms / 1000],
    )?;
    Ok(id)
}

/// Parses `name@1.2.3+build` / `1.2.3` into a semver triple (with pre-release ordering ignored).
fn semver(version: &str) -> Option<(u64, u64, u64, String)> {
    let v = version.rsplit('@').next().unwrap_or(version);
    let v = v.split('+').next().unwrap_or(v);
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, p.to_string()),
        None => (v, String::new()),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.trim_start_matches('v').parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch, pre))
}

/// Orders two releases of an organization: semver when both parse (and share the package name),
/// else by creation time, as Sentry does by default.
pub fn release_cmp(conn: &Connection, org_id: i64, a: &str, b: &str) -> rusqlite::Result<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if a == b {
        return Ok(Ordering::Equal);
    }
    let pkg = |v: &str| v.rsplit_once('@').map(|(p, _)| p.to_string());
    if pkg(a) == pkg(b)
        && let (Some(sa), Some(sb)) = (semver(a), semver(b))
    {
        let o = (sa.0, sa.1, sa.2).cmp(&(sb.0, sb.1, sb.2));
        if o != Ordering::Equal {
            return Ok(o);
        }
        // 1.0.0-beta < 1.0.0
        return Ok(match (sa.3.is_empty(), sb.3.is_empty()) {
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => sa.3.cmp(&sb.3),
        });
    }
    let created = |v: &str| -> rusqlite::Result<Option<(i64, i64)>> {
        conn.query_row(
            "SELECT date_created, id FROM releases WHERE org_id = ? AND version = ?",
            params![org_id, v],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
    };
    Ok(match (created(a)?, created(b)?) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    })
}

struct IssueState {
    _id: i64,
    short_id: i64,
    status: String,
    resolution: Option<String>,
    resolved_in_release: Option<String>,
    resolved_at: Option<i64>,
    ignore_until: Option<i64>,
    ignore_count: Option<i64>,
    ignore_window: Option<i64>,
    ignore_user_count: Option<i64>,
    ignored_at: Option<i64>,
    ignored_times_seen: Option<i64>,
    ignored_users_seen: Option<i64>,
    times_seen: i64,
    users_seen: i64,
    level: String,
}

fn load_issue(conn: &Connection, id: i64) -> rusqlite::Result<IssueState> {
    conn.query_row(
        "SELECT id, short_id, status, resolution, resolved_in_release, resolved_at, ignore_until, ignore_count, ignore_window,
                ignore_user_count, ignored_at, ignored_times_seen, ignored_users_seen, times_seen, users_seen, level
         FROM issues WHERE id = ?",
        [id],
        |r| {
            Ok(IssueState {
                _id: r.get(0)?,
                short_id: r.get(1)?,
                status: r.get(2)?,
                resolution: r.get(3)?,
                resolved_in_release: r.get(4)?,
                resolved_at: r.get(5)?,
                ignore_until: r.get(6)?,
                ignore_count: r.get(7)?,
                ignore_window: r.get(8)?,
                ignore_user_count: r.get(9)?,
                ignored_at: r.get(10)?,
                ignored_times_seen: r.get(11)?,
                ignored_users_seen: r.get(12)?,
                times_seen: r.get(13)?,
                users_seen: r.get(14)?,
                level: r.get(15)?,
            })
        },
    )
}

/// Follows merges to the issue that absorbed `id`.
fn resolve_merged(conn: &Connection, mut id: i64) -> rusqlite::Result<i64> {
    for _ in 0..16 {
        let merged: Option<i64> = conn.query_row("SELECT merged_into FROM issues WHERE id = ?", [id], |r| r.get(0))?;
        match merged {
            Some(m) => id = m,
            None => break,
        }
    }
    Ok(id)
}

pub fn add_activity(conn: &Connection, issue_id: i64, ty: &str, data: Value, user_id: Option<i64>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO issue_activity (issue_id, type, data, user_id, created_at) VALUES (?, ?, ?, ?, ?)",
        params![issue_id, ty, data.to_string(), user_id, now_s()],
    )?;
    Ok(())
}

pub fn save_event(conn: &mut Connection, e: &EventToSave) -> anyhow::Result<SaveOutcome> {
    let tx = conn.transaction()?;
    let level = e.event.get("level").and_then(Value::as_str).unwrap_or("error").to_string();
    let release = e.event.get("release").and_then(Value::as_str).map(str::to_string);
    let environment = e.event.get("environment").and_then(Value::as_str).map(str::to_string);
    let ts_s = e.timestamp_ms / 1000;

    // Duplicate delivery (offline cache resend): keep the first copy.
    let dup: Option<(i64, Option<i64>)> = tx
        .query_row(
            "SELECT id, issue_id FROM events WHERE project_id = ? AND event_id = ?",
            params![e.project_id, e.event_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((row, Some(issue_id))) = dup {
        let short_id: i64 = tx.query_row("SELECT short_id FROM issues WHERE id = ?", [issue_id], |r| r.get(0))?;
        return Ok(SaveOutcome {
            issue_id,
            short_id,
            event_row_id: row,
            is_new_issue: false,
            is_regression: false,
            unignored: false,
            duplicate: true,
            level,
        });
    }

    if let Some(r) = &release {
        ensure_release(&tx, e.org_id, e.project_id, r, e.timestamp_ms)?;
    }

    // Find the issue by any of the event's hashes (in order of preference).
    let mut found: Option<i64> = None;
    for h in &e.grouping.hashes {
        if let Some(id) = tx
            .query_row("SELECT issue_id FROM grouphashes WHERE project_id = ? AND hash = ?", params![e.project_id, h], |r| r.get(0))
            .optional()?
        {
            found = Some(resolve_merged(&tx, id)?);
            break;
        }
    }

    let mut is_new_issue = false;
    let mut is_regression = false;
    let mut unignored = false;
    let issue_id = match found {
        Some(id) => id,
        None => {
            let short_id: i64 = tx.query_row(
                "UPDATE projects SET next_short_id = next_short_id + 1 WHERE id = ? RETURNING next_short_id - 1",
                [e.project_id],
                |r| r.get(0),
            )?;
            let ty = e.event.get("type").and_then(Value::as_str).unwrap_or("error");
            tx.execute(
                "INSERT INTO issues (project_id, short_id, title, culprit, level, type, platform, metadata, status, substatus,
                                     first_seen, last_seen, first_release, last_release, is_crash, grouping)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'unresolved', 'new', ?, ?, ?, ?, ?, ?)",
                params![
                    e.project_id,
                    short_id,
                    e.summary.title,
                    e.summary.culprit,
                    level,
                    ty,
                    e.event.get("platform").and_then(Value::as_str),
                    e.summary.metadata.to_string(),
                    ts_s,
                    ts_s,
                    release,
                    release,
                    e.is_crash as i64,
                    json!({
                        "variant": e.grouping.variant,
                        "components": e.grouping.components,
                        "rule": e.event.pointer("/_fingerprint_info/matched_rule/text"),
                    })
                    .to_string(),
                ],
            )?;
            is_new_issue = true;
            let id = tx.last_insert_rowid();
            if let Some(r) = &release {
                tx.execute(
                    "UPDATE release_projects SET new_issues = new_issues + 1
                     WHERE project_id = ? AND release_id = (SELECT id FROM releases WHERE org_id = ? AND version = ?)",
                    params![e.project_id, e.org_id, r],
                )?;
            }
            id
        }
    };
    // Remember every hash of this event for the issue (the system hash may be new).
    for h in &e.grouping.hashes {
        tx.execute(
            "INSERT INTO grouphashes (project_id, hash, issue_id) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
            params![e.project_id, h, issue_id],
        )?;
    }

    // Users affected.
    let mut new_user = false;
    if let Some(u) = e.user_key {
        new_user = tx.execute(
            "INSERT INTO issue_users (issue_id, user_key, first_seen) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
            params![issue_id, u, ts_s],
        )? > 0;
    }

    let state = load_issue(&tx, issue_id)?;
    let short_id = state.short_id;
    if !is_new_issue {
        match state.status.as_str() {
            "resolved" => {
                let regress = match (state.resolution.as_deref(), &state.resolved_in_release, &release) {
                    // Resolved in a given release (or "next release", stored as the release that
                    // was current then): events from that release or older are expected.
                    (Some("in_release"), Some(rr), Some(er)) => {
                        release_cmp(&tx, e.org_id, er, rr)? != std::cmp::Ordering::Less
                    }
                    (Some("in_next_release"), Some(rr), Some(er)) => {
                        release_cmp(&tx, e.org_id, er, rr)? == std::cmp::Ordering::Greater
                    }
                    (Some("in_release" | "in_next_release"), Some(_), None) => false,
                    // Plain resolve: any event after the resolution time.
                    _ => state.resolved_at.is_none_or(|t| e.received_ms / 1000 >= t),
                };
                if regress {
                    is_regression = true;
                    tx.execute(
                        "UPDATE issues SET status = 'unresolved', substatus = 'regressed', resolved_at = NULL,
                         resolution = NULL, resolved_in_release = NULL WHERE id = ?",
                        [issue_id],
                    )?;
                    add_activity(
                        &tx,
                        issue_id,
                        "set_regression",
                        json!({"version": release, "event_id": e.event_id}),
                        None,
                    )?;
                }
            }
            "ignored" => {
                let now = now_s();
                let since_count = state.times_seen + 1 - state.ignored_times_seen.unwrap_or(0);
                let since_users = state.users_seen + new_user as i64 - state.ignored_users_seen.unwrap_or(0);
                let mut why = None;
                if state.ignore_until.is_some_and(|t| now >= t) {
                    why = Some("until_time");
                } else if let Some(n) = state.ignore_count {
                    let within = match state.ignore_window {
                        Some(w) => {
                            let since: i64 = tx.query_row(
                                "SELECT COALESCE(SUM(events), 0) FROM issue_hourly WHERE issue_id = ? AND hour >= ?",
                                params![issue_id, (now - w * 60) / 3600 * 3600],
                                |r| r.get(0),
                            )?;
                            since + 1
                        }
                        None => since_count,
                    };
                    if within >= n {
                        why = Some("count");
                    }
                } else if state.ignore_user_count.is_some_and(|n| since_users >= n) {
                    why = Some("user_count");
                }
                if let Some(why) = why {
                    unignored = true;
                    tx.execute(
                        "UPDATE issues SET status = 'unresolved', substatus = 'escalating', ignore_until = NULL, ignore_count = NULL,
                         ignore_window = NULL, ignore_user_count = NULL, ignore_user_window = NULL, ignored_at = NULL WHERE id = ?",
                        [issue_id],
                    )?;
                    add_activity(&tx, issue_id, "set_unresolved", json!({"reason": why, "event_id": e.event_id}), None)?;
                }
                let _ = state.ignored_at;
            }
            _ => {}
        }
    }

    let new_level = if level_rank(&level) > level_rank(&state.level) { level.clone() } else { state.level.clone() };
    tx.execute(
        "UPDATE issues SET times_seen = times_seen + 1, users_seen = users_seen + ?, last_seen = MAX(last_seen, ?),
                first_seen = MIN(first_seen, ?), level = ?, last_release = COALESCE(?, last_release),
                is_crash = MAX(is_crash, ?),
                substatus = CASE WHEN status = 'unresolved' AND substatus = 'new' AND first_seen < ? - 7*86400 THEN 'ongoing' ELSE substatus END
         WHERE id = ?",
        params![new_user as i64, ts_s, ts_s, new_level, release, e.is_crash as i64, ts_s, issue_id],
    )?;
    tx.execute(
        "INSERT INTO issue_hourly (issue_id, hour, events) VALUES (?, ?, 1)
         ON CONFLICT (issue_id, hour) DO UPDATE SET events = events + 1",
        params![issue_id, ts_s / 3600 * 3600],
    )?;
    for (k, v) in e.tags {
        tx.execute(
            "INSERT INTO issue_tags (issue_id, key, value, times_seen, first_seen, last_seen) VALUES (?, ?, ?, 1, ?, ?)
             ON CONFLICT (issue_id, key, value) DO UPDATE SET times_seen = times_seen + 1,
               first_seen = MIN(first_seen, excluded.first_seen), last_seen = MAX(last_seen, excluded.last_seen)",
            params![issue_id, k, v, ts_s, ts_s],
        )?;
    }

    let tags_json = Value::Object(e.tags.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect());
    let missing = (!e.missing_debug_ids.is_empty()).then(|| serde_json::to_string(e.missing_debug_ids).unwrap());
    let event_row_id = match dup {
        // A row without an issue (stored before grouping, e.g. reprocessing) is updated in place.
        Some((row, None)) => {
            tx.execute(
                "UPDATE events SET issue_id = ?, timestamp = ?, level = ?, title = ?, culprit = ?, tags = ?, data = ?, missing_debug_ids = ?, primary_hash = ? WHERE id = ?",
                params![issue_id, e.timestamp_ms, level, e.summary.title, e.summary.culprit, tags_json.to_string(), pack(e.event), missing, e.grouping.hashes.first(), row],
            )?;
            row
        }
        _ => {
            tx.execute(
                "INSERT INTO events (event_id, project_id, issue_id, timestamp, received, level, platform, release, environment,
                                     user_key, title, culprit, tags, data, missing_debug_ids, primary_hash)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    e.event_id,
                    e.project_id,
                    issue_id,
                    e.timestamp_ms,
                    e.received_ms,
                    level,
                    e.event.get("platform").and_then(Value::as_str),
                    release,
                    environment,
                    e.user_key,
                    e.summary.title,
                    e.summary.culprit,
                    tags_json.to_string(),
                    pack(e.event),
                    missing,
                    e.grouping.hashes.first(),
                ],
            )?;
            tx.last_insert_rowid()
        }
    };
    // Feedback that arrived before its event gets linked now.
    tx.execute(
        "UPDATE feedback SET issue_id = ? WHERE project_id = ? AND associated_event_id = ? AND issue_id IS NULL",
        params![issue_id, e.project_id, e.event_id],
    )?;
    tx.commit()?;
    Ok(SaveOutcome {
        issue_id,
        short_id,
        event_row_id,
        is_new_issue,
        is_regression,
        unignored,
        duplicate: false,
        level,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, create_org, create_project};

    #[test]
    fn semver_order() {
        assert!(semver("game@1.2.3").unwrap() < semver("game@1.10.0").unwrap());
        assert_eq!(semver("1.0").unwrap().0, 1);
        assert!(semver("game@abc").is_none());
    }

    fn setup() -> (Db, i64, i64) {
        let db = Db::open_in_memory().unwrap();
        let (org, p) = {
            let c = db.lock();
            let org = create_org(&c, "o", "O").unwrap();
            let p = create_project(&c, org, "p", "P", None).unwrap();
            (org, p)
        };
        (db, org, p)
    }

    fn save(db: &Db, org: i64, p: i64, id: &str, hash: &str, release: Option<&str>, user: Option<&str>) -> SaveOutcome {
        let mut ev = json!({"level": "error", "platform": "csharp", "type": "error"});
        if let Some(r) = release {
            ev["release"] = json!(r);
        }
        let g = GroupingResult { hashes: vec![hash.into()], variant: "app".into(), components: vec![] };
        let s = EventSummary { title: "T".into(), culprit: None, metadata: json!({}) };
        let mut c = db.lock();
        save_event(&mut c, &EventToSave {
            project_id: p, org_id: org, event_id: id, event: &ev, timestamp_ms: crate::db::now_ms(), received_ms: crate::db::now_ms(),
            grouping: &g, summary: &s, tags: &[("level".into(), "error".into())], user_key: user, is_crash: false, missing_debug_ids: &[],
        }).unwrap()
    }

    #[test]
    fn groups_counts_and_duplicates() {
        let (db, org, p) = setup();
        let a = save(&db, org, p, "e1", "h1", Some("g@1.0.0"), Some("id:u1"));
        assert!(a.is_new_issue);
        assert_eq!(a.short_id, 1);
        let b = save(&db, org, p, "e2", "h1", Some("g@1.0.0"), Some("id:u2"));
        assert_eq!(b.issue_id, a.issue_id);
        assert!(!b.is_new_issue);
        let d = save(&db, org, p, "e2", "h1", Some("g@1.0.0"), Some("id:u2"));
        assert!(d.duplicate);
        let c = save(&db, org, p, "e3", "h2", None, Some("id:u1"));
        assert_ne!(c.issue_id, a.issue_id);
        assert_eq!(c.short_id, 2);
        let conn = db.lock();
        let (times, users): (i64, i64) = conn.query_row("SELECT times_seen, users_seen FROM issues WHERE id = ?", [a.issue_id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((times, users), (2, 2));
        let new_issues: i64 = conn.query_row("SELECT new_issues FROM release_projects", [], |r| r.get(0)).unwrap();
        assert_eq!(new_issues, 1);
    }

    #[test]
    fn regression_after_plain_resolve() {
        let (db, org, p) = setup();
        let a = save(&db, org, p, "e1", "h1", None, None);
        db.lock().execute("UPDATE issues SET status='resolved', resolution='resolved', resolved_at=? WHERE id=?", params![now_s() - 10, a.issue_id]).unwrap();
        let b = save(&db, org, p, "e2", "h1", None, None);
        assert!(b.is_regression);
        let st: String = db.lock().query_row("SELECT status || '/' || substatus FROM issues WHERE id=?", [a.issue_id], |r| r.get(0)).unwrap();
        assert_eq!(st, "unresolved/regressed");
    }

    #[test]
    fn resolved_in_release_ignores_older_releases() {
        let (db, org, p) = setup();
        let a = save(&db, org, p, "e1", "h1", Some("g@1.0.0"), None);
        db.lock().execute("UPDATE issues SET status='resolved', resolution='in_release', resolved_in_release='g@1.1.0', resolved_at=? WHERE id=?", params![now_s(), a.issue_id]).unwrap();
        let old = save(&db, org, p, "e2", "h1", Some("g@1.0.0"), None);
        assert!(!old.is_regression, "an event from the old release is expected");
        let fixed = save(&db, org, p, "e3", "h1", Some("g@1.1.0"), None);
        assert!(fixed.is_regression, "the release that should have fixed it still has it");
    }

    #[test]
    fn resolved_in_next_release() {
        let (db, org, p) = setup();
        let a = save(&db, org, p, "e1", "h1", Some("g@1.0.0"), None);
        db.lock().execute("UPDATE issues SET status='resolved', resolution='in_next_release', resolved_in_release='g@1.0.0', resolved_at=? WHERE id=?", params![now_s(), a.issue_id]).unwrap();
        assert!(!save(&db, org, p, "e2", "h1", Some("g@1.0.0"), None).is_regression);
        assert!(save(&db, org, p, "e3", "h1", Some("g@1.0.1"), None).is_regression);
    }

    #[test]
    fn ignore_until_count() {
        let (db, org, p) = setup();
        let a = save(&db, org, p, "e1", "h1", None, None);
        db.lock().execute("UPDATE issues SET status='ignored', ignore_count=3, ignored_times_seen=times_seen WHERE id=?", [a.issue_id]).unwrap();
        assert!(!save(&db, org, p, "e2", "h1", None, None).unignored);
        assert!(!save(&db, org, p, "e3", "h1", None, None).unignored);
        assert!(save(&db, org, p, "e4", "h1", None, None).unignored);
    }

    #[test]
    fn ignore_forever_stays_ignored() {
        let (db, org, p) = setup();
        let a = save(&db, org, p, "e1", "h1", None, None);
        db.lock().execute("UPDATE issues SET status='ignored' WHERE id=?", [a.issue_id]).unwrap();
        for i in 0..5 {
            assert!(!save(&db, org, p, &format!("x{i}"), "h1", None, None).unignored);
        }
    }

    #[test]
    fn merged_issue_receives_events() {
        let (db, org, p) = setup();
        let a = save(&db, org, p, "e1", "h1", None, None);
        let b = save(&db, org, p, "e2", "h2", None, None);
        db.lock().execute("UPDATE issues SET merged_into=? WHERE id=?", params![a.issue_id, b.issue_id]).unwrap();
        assert_eq!(save(&db, org, p, "e3", "h2", None, None).issue_id, a.issue_id);
    }
}
