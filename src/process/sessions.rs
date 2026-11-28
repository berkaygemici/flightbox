//! Release health input: `session` updates (one per session, several updates each) and
//! `sessions` aggregates. Statuses as in the SDK protocol
//! (<https://develop.sentry.dev/sdk/telemetry/sessions/>): `ok`, `exited`, `crashed`, `abnormal`,
//! `errored`, and `unhandled` (an unhandled error that did not end the process).

use rusqlite::{Connection, params};
use serde_json::Value;

use super::normalize::parse_timestamp_ms;

fn status_rank(s: &str) -> i32 {
    // Terminal states win over open ones; a crash wins over everything.
    match s {
        "crashed" => 5,
        "abnormal" => 4,
        "unhandled" => 3,
        "errored" => 2,
        "exited" => 1,
        _ => 0, // ok
    }
}

#[derive(Debug, PartialEq)]
pub enum SessionError {
    Invalid(&'static str),
}

/// Upserts one session update. Returns the stored status.
pub fn apply_session_update(conn: &Connection, project_id: i64, payload: &Value, received_ms: i64) -> Result<String, SessionError> {
    let sid = payload.get("sid").and_then(Value::as_str).ok_or(SessionError::Invalid("missing sid"))?;
    let release = payload
        .pointer("/attrs/release")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or(SessionError::Invalid("missing release"))?;
    let environment = payload.pointer("/attrs/environment").and_then(Value::as_str).unwrap_or("production");
    let started = payload.get("started").and_then(parse_timestamp_ms).unwrap_or(received_ms);
    let updated = payload.get("timestamp").and_then(parse_timestamp_ms).unwrap_or(received_ms);
    let errors = payload.get("errors").and_then(Value::as_i64).unwrap_or(0);
    let mut status = payload.get("status").and_then(Value::as_str).unwrap_or("ok").to_string();
    if status == "ok" && errors > 0 {
        status = "errored".into();
    }
    if status_rank(&status) == 0 && status != "ok" {
        status = "ok".into();
    }
    let duration = payload.get("duration").and_then(Value::as_f64);
    let did = payload.get("did").and_then(Value::as_str);
    let mechanism = payload.get("abnormal_mechanism").and_then(Value::as_str);

    conn.execute(
        "INSERT INTO app_sessions (project_id, sid, did, release, environment, started, updated, status, errors, duration, abnormal_mechanism)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (project_id, sid) DO UPDATE SET
            did = COALESCE(app_sessions.did, excluded.did),
            updated = MAX(app_sessions.updated, excluded.updated),
            errors = MAX(app_sessions.errors, excluded.errors),
            duration = MAX(COALESCE(app_sessions.duration, 0), COALESCE(excluded.duration, 0)),
            abnormal_mechanism = COALESCE(excluded.abnormal_mechanism, app_sessions.abnormal_mechanism),
            status = CASE
                WHEN (CASE excluded.status WHEN 'crashed' THEN 5 WHEN 'abnormal' THEN 4 WHEN 'unhandled' THEN 3 WHEN 'errored' THEN 2 WHEN 'exited' THEN 1 ELSE 0 END)
                   > (CASE app_sessions.status WHEN 'crashed' THEN 5 WHEN 'abnormal' THEN 4 WHEN 'unhandled' THEN 3 WHEN 'errored' THEN 2 WHEN 'exited' THEN 1 ELSE 0 END)
                THEN excluded.status ELSE app_sessions.status END",
        params![project_id, sid, did, release, environment, started, updated, status, errors, duration, mechanism],
    )
    .map_err(|_| SessionError::Invalid("storage"))?;
    let stored: String = conn
        .query_row("SELECT status FROM app_sessions WHERE project_id = ? AND sid = ?", params![project_id, sid], |r| r.get(0))
        .map_err(|_| SessionError::Invalid("storage"))?;
    Ok(stored)
}

/// Stores a `sessions` aggregate item (server-mode SDKs).
pub fn apply_session_aggregates(conn: &Connection, project_id: i64, payload: &Value) -> Result<usize, SessionError> {
    let release = payload
        .pointer("/attrs/release")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or(SessionError::Invalid("missing release"))?;
    let environment = payload.pointer("/attrs/environment").and_then(Value::as_str).unwrap_or("production");
    let mut n = 0;
    for agg in payload.get("aggregates").and_then(Value::as_array).into_iter().flatten() {
        let Some(started) = agg.get("started").and_then(parse_timestamp_ms) else { continue };
        let bucket = started / 1000 / 3600 * 3600;
        let did = agg.get("did").and_then(Value::as_str).unwrap_or("");
        let c = |k: &str| agg.get(k).and_then(Value::as_i64).unwrap_or(0);
        conn.execute(
            "INSERT INTO session_aggregates (project_id, release, environment, bucket, did, exited, errored, abnormal, unhandled, crashed)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (project_id, release, environment, bucket, did) DO UPDATE SET
                exited = exited + excluded.exited, errored = errored + excluded.errored, abnormal = abnormal + excluded.abnormal,
                unhandled = unhandled + excluded.unhandled, crashed = crashed + excluded.crashed",
            params![project_id, release, environment, bucket, did, c("exited"), c("errored"), c("abnormal"), c("unhandled"), c("crashed")],
        )
        .map_err(|_| SessionError::Invalid("storage"))?;
        n += 1;
    }
    Ok(n)
}

/// Release health for one release (all environments when `environment` is None).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Health {
    pub sessions: i64,
    pub crashed: i64,
    pub abnormal: i64,
    pub unhandled: i64,
    pub errored: i64,
    pub users: i64,
    pub crashed_users: i64,
    pub crash_free_sessions: Option<f64>,
    pub crash_free_users: Option<f64>,
}

pub fn release_health(
    conn: &Connection,
    project_id: i64,
    release: &str,
    environment: Option<&str>,
    since_ms: i64,
) -> rusqlite::Result<Health> {
    let env = environment.unwrap_or("");
    let (sessions, crashed, abnormal, unhandled, errored, users, crashed_users): (i64, i64, i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT COUNT(*),
                SUM(status = 'crashed'), SUM(status = 'abnormal'), SUM(status = 'unhandled'),
                SUM(status IN ('errored', 'unhandled', 'crashed', 'abnormal') OR errors > 0),
                COUNT(DISTINCT did),
                COUNT(DISTINCT CASE WHEN status = 'crashed' THEN did END)
         FROM app_sessions WHERE project_id = ? AND release = ? AND (? = '' OR environment = ?) AND started >= ?",
        params![project_id, release, env, env, since_ms],
        |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0), r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                r.get::<_, Option<i64>>(3)?.unwrap_or(0), r.get::<_, Option<i64>>(4)?.unwrap_or(0), r.get(5)?, r.get(6)?)),
    )?;
    // Aggregates: each row counts `exited + errored + abnormal + unhandled + crashed` sessions.
    let (a_total, a_crashed, a_abnormal, a_unhandled, a_errored): (i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(exited + errored + abnormal + unhandled + crashed), 0), COALESCE(SUM(crashed), 0),
                COALESCE(SUM(abnormal), 0), COALESCE(SUM(unhandled), 0), COALESCE(SUM(errored + unhandled + crashed + abnormal), 0)
         FROM session_aggregates WHERE project_id = ? AND release = ? AND (? = '' OR environment = ?) AND bucket >= ?",
        params![project_id, release, env, env, since_ms / 1000],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    let sessions = sessions + a_total;
    let crashed = crashed + a_crashed;
    let rate = |bad: i64, total: i64| (total > 0).then(|| 100.0 * (1.0 - bad as f64 / total as f64));
    Ok(Health {
        sessions,
        crashed,
        abnormal: abnormal + a_abnormal,
        unhandled: unhandled + a_unhandled,
        errored: errored + a_errored,
        users,
        crashed_users,
        crash_free_sessions: rate(crashed, sessions),
        crash_free_users: rate(crashed_users, users),
    })
}

/// Release adoption over the last 24 hours, as Sentry computes it
/// (src/sentry/release_health/metrics.py, get_release_adoption): the release's share of the
/// project's players (`adoption`) and sessions (`sessions_adoption`), in percent.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Adoption {
    pub adoption: Option<f64>,
    pub sessions_adoption: Option<f64>,
    pub users_24h: i64,
    pub sessions_24h: i64,
    pub project_users_24h: i64,
    pub project_sessions_24h: i64,
}

pub fn release_adoption(conn: &Connection, project_id: i64, release: &str, environment: Option<&str>, now_ms: i64) -> rusqlite::Result<Adoption> {
    let env = environment.unwrap_or("");
    let since = now_ms - 86_400_000;
    // Sessions and distinct players, for one release or (release = '') the whole project.
    let count = |rel: &str| -> rusqlite::Result<(i64, i64)> {
        conn.query_row(
            "SELECT (SELECT COUNT(*) FROM app_sessions WHERE project_id = ?1 AND (?2 = '' OR release = ?2) AND (?3 = '' OR environment = ?3) AND started >= ?4)
                  + (SELECT COALESCE(SUM(exited + errored + abnormal + unhandled + crashed), 0) FROM session_aggregates
                     WHERE project_id = ?1 AND (?2 = '' OR release = ?2) AND (?3 = '' OR environment = ?3) AND bucket >= ?4 / 1000),
                    (SELECT COUNT(*) FROM (
                        SELECT did FROM app_sessions WHERE project_id = ?1 AND (?2 = '' OR release = ?2) AND (?3 = '' OR environment = ?3) AND started >= ?4 AND did IS NOT NULL
                        UNION SELECT did FROM session_aggregates WHERE project_id = ?1 AND (?2 = '' OR release = ?2) AND (?3 = '' OR environment = ?3) AND bucket >= ?4 / 1000 AND did != ''))",
            params![project_id, rel, env, since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    };
    let (sessions, users) = count(release)?;
    let (all_sessions, all_users) = count("")?;
    let pct = |part: i64, total: i64| (part > 0 && total > 0).then(|| part as f64 * 100.0 / total as f64);
    Ok(Adoption {
        adoption: pct(users, all_users),
        sessions_adoption: pct(sessions, all_sessions),
        users_24h: users,
        sessions_24h: sessions,
        project_users_24h: all_users,
        project_sessions_24h: all_sessions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, create_org, create_project};
    use serde_json::json;

    fn upd(sid: &str, did: &str, status: Option<&str>, errors: i64, ts: &str) -> Value {
        let mut v = json!({"sid": sid, "did": did, "started": "2026-11-28T02:00:00Z", "timestamp": ts, "errors": errors,
                           "attrs": {"release": "g@1", "environment": "demo"}});
        if let Some(s) = status {
            v["status"] = json!(s);
        }
        v
    }

    #[test]
    fn session_lifecycle_and_health() {
        let db = Db::open_in_memory().unwrap();
        let c = db.lock();
        let org = create_org(&c, "o", "O").unwrap();
        let p = create_project(&c, org, "p", "P", None).unwrap();
        let t = "2026-11-28T02:00:05Z";
        assert_eq!(apply_session_update(&c, p, &upd("s1", "u1", None, 0, t), 0).unwrap(), "ok");
        assert_eq!(apply_session_update(&c, p, &upd("s1", "u1", None, 1, t), 0).unwrap(), "errored");
        assert_eq!(apply_session_update(&c, p, &upd("s1", "u1", Some("exited"), 1, t), 0).unwrap(), "errored");
        apply_session_update(&c, p, &upd("s2", "u1", Some("crashed"), 1, t), 0).unwrap();
        // A late "ok" update never downgrades a crash.
        assert_eq!(apply_session_update(&c, p, &upd("s2", "u1", None, 0, t), 0).unwrap(), "crashed");
        apply_session_update(&c, p, &upd("s3", "u2", Some("exited"), 0, t), 0).unwrap();
        apply_session_update(&c, p, &upd("s4", "u3", Some("unhandled"), 1, t), 0).unwrap();
        let h = release_health(&c, p, "g@1", None, 0).unwrap();
        assert_eq!(h.sessions, 4);
        assert_eq!(h.crashed, 1);
        assert_eq!(h.unhandled, 1);
        assert_eq!(h.users, 3);
        assert_eq!(h.crashed_users, 1);
        assert_eq!(h.crash_free_sessions, Some(75.0));
        assert!((h.crash_free_users.unwrap() - 66.666).abs() < 0.01);
        assert_eq!(release_health(&c, p, "g@1", Some("prod"), 0).unwrap().sessions, 0);
    }

    #[test]
    fn aggregates() {
        let db = Db::open_in_memory().unwrap();
        let c = db.lock();
        let org = create_org(&c, "o", "O").unwrap();
        let p = create_project(&c, org, "p", "P", None).unwrap();
        let payload = json!({"aggregates": [{"started": "2026-11-28T02:00:00Z", "exited": 8, "crashed": 2}], "attrs": {"release": "g@2"}});
        assert_eq!(apply_session_aggregates(&c, p, &payload).unwrap(), 1);
        let h = release_health(&c, p, "g@2", None, 0).unwrap();
        assert_eq!((h.sessions, h.crashed), (10, 2));
        assert_eq!(h.crash_free_sessions, Some(80.0));
    }

    #[test]
    fn rejects_without_release() {
        let db = Db::open_in_memory().unwrap();
        let c = db.lock();
        assert!(apply_session_update(&c, 1, &json!({"sid": "x"}), 0).is_err());
    }
}
