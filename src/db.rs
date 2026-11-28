//! SQLite storage. One file, WAL mode, one connection behind a mutex: the service writes a few
//! events per second at most, and SQLite serves that from a single connection comfortably.
//! Large blobs (attachments, minidumps, debug files) live on disk next to the database.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, params};

pub use rusqlite;

const SCHEMA: &[&str] = &[
    // v1
    r#"
CREATE TABLE organizations (
    id INTEGER PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    password_hash TEXT,
    is_admin INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE api_tokens (
    id INTEGER PRIMARY KEY,
    user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    token_hint TEXT NOT NULL,
    name TEXT NOT NULL,
    scopes TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'api',
    created_at INTEGER NOT NULL,
    expires_at INTEGER,
    last_used_at INTEGER
);
CREATE TABLE projects (
    id INTEGER PRIMARY KEY,
    org_id INTEGER NOT NULL REFERENCES organizations(id),
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    platform TEXT,
    created_at INTEGER NOT NULL,
    event_retention_days INTEGER NOT NULL DEFAULT 90,
    minidump_retention_days INTEGER NOT NULL DEFAULT 30,
    next_short_id INTEGER NOT NULL DEFAULT 1,
    settings TEXT NOT NULL DEFAULT '{}',
    UNIQUE (org_id, slug)
);
CREATE TABLE project_keys (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    public_key TEXT NOT NULL UNIQUE,
    secret_key TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT 'Default',
    is_active INTEGER NOT NULL DEFAULT 1,
    rate_limit_count INTEGER,
    rate_limit_window INTEGER,
    created_at INTEGER NOT NULL
);

CREATE TABLE repositories (
    id INTEGER PRIMARY KEY,
    org_id INTEGER NOT NULL REFERENCES organizations(id),
    name TEXT NOT NULL,
    provider TEXT,
    url TEXT,
    created_at INTEGER NOT NULL,
    UNIQUE (org_id, name)
);
CREATE TABLE releases (
    id INTEGER PRIMARY KEY,
    org_id INTEGER NOT NULL REFERENCES organizations(id),
    version TEXT NOT NULL,
    ref TEXT,
    url TEXT,
    date_created INTEGER NOT NULL,
    date_started INTEGER,
    date_released INTEGER,
    owner TEXT,
    UNIQUE (org_id, version)
);
CREATE TABLE release_projects (
    release_id INTEGER NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    first_event INTEGER,
    last_event INTEGER,
    new_issues INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (release_id, project_id)
);
CREATE TABLE release_commits (
    release_id INTEGER NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    repository TEXT,
    commit_id TEXT NOT NULL,
    author_name TEXT,
    author_email TEXT,
    message TEXT,
    timestamp TEXT,
    PRIMARY KEY (release_id, idx)
);
CREATE TABLE deploys (
    id INTEGER PRIMARY KEY,
    release_id INTEGER NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    environment TEXT NOT NULL,
    name TEXT,
    url TEXT,
    date_started INTEGER,
    date_finished INTEGER NOT NULL
);

CREATE TABLE issues (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    short_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    culprit TEXT,
    level TEXT NOT NULL,
    type TEXT NOT NULL,
    platform TEXT,
    metadata TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'unresolved',
    substatus TEXT,
    resolved_at INTEGER,
    resolution TEXT,
    resolved_in_release TEXT,
    ignore_until INTEGER,
    ignore_count INTEGER,
    ignore_window INTEGER,
    ignore_user_count INTEGER,
    ignore_user_window INTEGER,
    ignored_at INTEGER,
    ignored_times_seen INTEGER,
    ignored_users_seen INTEGER,
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    times_seen INTEGER NOT NULL DEFAULT 0,
    users_seen INTEGER NOT NULL DEFAULT 0,
    first_release TEXT,
    last_release TEXT,
    is_crash INTEGER NOT NULL DEFAULT 0,
    merged_into INTEGER,
    grouping TEXT NOT NULL DEFAULT '{}',
    UNIQUE (project_id, short_id)
);
CREATE INDEX issues_by_last_seen ON issues (project_id, last_seen);
CREATE INDEX issues_by_status ON issues (project_id, status);
CREATE TABLE grouphashes (
    project_id INTEGER NOT NULL,
    hash TEXT NOT NULL,
    issue_id INTEGER NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    PRIMARY KEY (project_id, hash)
) WITHOUT ROWID;
CREATE INDEX grouphashes_by_issue ON grouphashes (issue_id);
CREATE TABLE issue_users (
    issue_id INTEGER NOT NULL,
    user_key TEXT NOT NULL,
    first_seen INTEGER NOT NULL,
    PRIMARY KEY (issue_id, user_key)
) WITHOUT ROWID;
CREATE TABLE issue_tags (
    issue_id INTEGER NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    times_seen INTEGER NOT NULL,
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    PRIMARY KEY (issue_id, key, value)
) WITHOUT ROWID;
CREATE TABLE issue_hourly (
    issue_id INTEGER NOT NULL,
    hour INTEGER NOT NULL,
    events INTEGER NOT NULL,
    PRIMARY KEY (issue_id, hour)
) WITHOUT ROWID;
CREATE TABLE issue_activity (
    id INTEGER PRIMARY KEY,
    issue_id INTEGER NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    type TEXT NOT NULL,
    data TEXT NOT NULL DEFAULT '{}',
    user_id INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX issue_activity_by_issue ON issue_activity (issue_id, created_at);

CREATE TABLE events (
    id INTEGER PRIMARY KEY,
    event_id TEXT NOT NULL,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    issue_id INTEGER,
    timestamp INTEGER NOT NULL,
    received INTEGER NOT NULL,
    level TEXT NOT NULL,
    platform TEXT,
    release TEXT,
    environment TEXT,
    user_key TEXT,
    title TEXT NOT NULL,
    culprit TEXT,
    tags TEXT NOT NULL DEFAULT '{}',
    data BLOB NOT NULL,
    missing_debug_ids TEXT,
    UNIQUE (project_id, event_id)
);
CREATE INDEX events_by_issue ON events (issue_id, timestamp);
CREATE INDEX events_by_project_time ON events (project_id, timestamp);
CREATE TABLE attachments (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    event_id TEXT NOT NULL,
    name TEXT NOT NULL,
    content_type TEXT,
    attachment_type TEXT NOT NULL,
    size INTEGER NOT NULL,
    sha1 TEXT NOT NULL,
    path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER
);
CREATE INDEX attachments_by_event ON attachments (project_id, event_id);
CREATE TABLE feedback (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    feedback_id TEXT NOT NULL,
    associated_event_id TEXT,
    issue_id INTEGER,
    name TEXT,
    email TEXT,
    message TEXT NOT NULL,
    url TEXT,
    release TEXT,
    environment TEXT,
    created_at INTEGER NOT NULL,
    data TEXT NOT NULL DEFAULT '{}',
    UNIQUE (project_id, feedback_id)
);
CREATE INDEX feedback_by_event ON feedback (project_id, associated_event_id);

CREATE TABLE app_sessions (
    project_id INTEGER NOT NULL,
    sid TEXT NOT NULL,
    did TEXT,
    release TEXT NOT NULL,
    environment TEXT NOT NULL,
    started INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    status TEXT NOT NULL,
    errors INTEGER NOT NULL DEFAULT 0,
    duration REAL,
    abnormal_mechanism TEXT,
    PRIMARY KEY (project_id, sid)
) WITHOUT ROWID;
CREATE INDEX app_sessions_by_release ON app_sessions (project_id, release, environment, started);
CREATE TABLE session_aggregates (
    project_id INTEGER NOT NULL,
    release TEXT NOT NULL,
    environment TEXT NOT NULL,
    bucket INTEGER NOT NULL,
    did TEXT NOT NULL DEFAULT '',
    exited INTEGER NOT NULL DEFAULT 0,
    errored INTEGER NOT NULL DEFAULT 0,
    abnormal INTEGER NOT NULL DEFAULT 0,
    unhandled INTEGER NOT NULL DEFAULT 0,
    crashed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (project_id, release, environment, bucket, did)
) WITHOUT ROWID;

CREATE TABLE outcomes (
    project_id INTEGER NOT NULL,
    hour INTEGER NOT NULL,
    category TEXT NOT NULL,
    outcome TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    quantity INTEGER NOT NULL,
    PRIMARY KEY (project_id, hour, category, outcome, reason)
) WITHOUT ROWID;

CREATE TABLE difs (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    debug_id TEXT NOT NULL,
    code_id TEXT,
    object_name TEXT,
    cpu_name TEXT,
    file_format TEXT NOT NULL,
    kind TEXT NOT NULL,
    features TEXT NOT NULL,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (project_id, path)
);
CREATE INDEX difs_by_debug_id ON difs (debug_id);
CREATE TABLE assemble_status (
    project_id INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    state TEXT NOT NULL,
    detail TEXT,
    result TEXT,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, checksum)
) WITHOUT ROWID;

CREATE TABLE alert_rules (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    conditions TEXT NOT NULL,
    filters TEXT NOT NULL DEFAULT '[]',
    actions TEXT NOT NULL,
    frequency_minutes INTEGER NOT NULL DEFAULT 30,
    created_at INTEGER NOT NULL
);
CREATE TABLE alert_fires (
    rule_id INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
    issue_id INTEGER NOT NULL DEFAULT 0,
    fired_at INTEGER NOT NULL,
    reason TEXT NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (rule_id, issue_id, fired_at)
) WITHOUT ROWID;

CREATE TABLE jobs (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    project_id INTEGER,
    payload TEXT NOT NULL DEFAULT '{}',
    path TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    run_after INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    last_error TEXT
);
CREATE INDEX jobs_by_run_after ON jobs (run_after);
"#,
    // v2: an alert fire is keyed by its reason too (one rule may fire for an issue twice in the
    // same second: new issue and frequency).
    r#"
CREATE TABLE alert_fires_v2 (
    rule_id INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
    issue_id INTEGER NOT NULL DEFAULT 0,
    reason TEXT NOT NULL,
    fired_at INTEGER NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (rule_id, issue_id, reason, fired_at)
) WITHOUT ROWID;
INSERT INTO alert_fires_v2 (rule_id, issue_id, reason, fired_at, delivered) SELECT rule_id, issue_id, reason, fired_at, delivered FROM alert_fires;
DROP TABLE alert_fires;
ALTER TABLE alert_fires_v2 RENAME TO alert_fires;
"#,
    // v3: every attempt to deliver an alert, so a broken webhook shows up in the UI.
    r#"
CREATE TABLE alert_deliveries (
    id INTEGER PRIMARY KEY,
    rule_id INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
    channel TEXT NOT NULL,
    target TEXT NOT NULL,
    title TEXT NOT NULL,
    status INTEGER,
    error TEXT,
    attempts INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    test INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX alert_deliveries_by_rule ON alert_deliveries (rule_id, id);
"#,
    // v4: assignment and manual priority (Sentry's GroupAssignee and Group.priority).
    r#"
ALTER TABLE issues ADD COLUMN assignee_id INTEGER REFERENCES users(id) ON DELETE SET NULL;
ALTER TABLE issues ADD COLUMN priority TEXT;
CREATE INDEX issues_by_assignee ON issues (assignee_id);
"#,
    // v5: links from an issue to tickets elsewhere (GitHub, Jira, Linear, ...).
    r#"
CREATE TABLE issue_links (
    id INTEGER PRIMARY KEY,
    issue_id INTEGER NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    title TEXT,
    user_id INTEGER,
    created_at INTEGER NOT NULL,
    UNIQUE (issue_id, url)
);
"#,
    // v6: saved issue searches (Sentry's issue views) and each member's starred ones.
    r#"
CREATE TABLE saved_views (
    id INTEGER PRIMARY KEY,
    org_id INTEGER NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    query TEXT NOT NULL,
    query_sort TEXT NOT NULL,
    projects TEXT NOT NULL,
    all_projects INTEGER NOT NULL DEFAULT 0,
    environments TEXT NOT NULL,
    time_filters TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX saved_views_by_org ON saved_views (org_id);
CREATE TABLE saved_view_stars (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    view_id INTEGER NOT NULL REFERENCES saved_views(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (user_id, view_id)
) WITHOUT ROWID;
"#,
    // v7: the grouping hash each event arrived with, so a merged issue can be split again.
    r#"
ALTER TABLE events ADD COLUMN primary_hash TEXT;
CREATE INDEX events_by_issue_hash ON events (issue_id, primary_hash);
"#,
    // v8: metric alert state, so a metric alert fires once when it crosses its threshold and
    // once more when it recovers (Sentry's incident status: critical, then resolved).
    r#"
CREATE TABLE alert_metric_state (
    rule_id INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    firing INTEGER NOT NULL,
    value REAL,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (rule_id, key)
) WITHOUT ROWID;
"#,
    // v9: the files each release commit changed (sentry-cli's patch_set), for suspect commits.
    r#"
CREATE TABLE release_commit_files (
    release_id INTEGER NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    path TEXT NOT NULL,
    type TEXT
);
CREATE INDEX release_commit_files_by_commit ON release_commit_files (release_id, idx);
"#,
];

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> anyhow::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> anyhow::Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        // Keep the page cache small: the box is shared (SQLite default would be ~2 MB anyway).
        conn.pragma_update(None, "cache_size", -8000)?;
        let db = Db {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> anyhow::Result<()> {
        let mut conn = self.lock();
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        for (i, sql) in SCHEMA.iter().enumerate() {
            let v = i as i64 + 1;
            if v <= version {
                continue;
            }
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", v)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` with the connection on a blocking thread.
    pub async fn call<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let db = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = db.lock();
            f(&mut conn)
        })
        .await?
    }
}

pub fn now_ms() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

pub fn now_s() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// Compresses an event payload for storage.
pub fn pack(json: &serde_json::Value) -> Vec<u8> {
    zstd::encode_all(&serde_json::to_vec(json).expect("value serializes")[..], 3).expect("zstd in memory")
}

pub fn unpack(blob: &[u8]) -> anyhow::Result<serde_json::Value> {
    Ok(serde_json::from_slice(&zstd::decode_all(blob)?)?)
}

/// Organization/project/key lookups shared by ingest and the API.
#[derive(Debug, Clone)]
pub struct ProjectRow {
    pub id: i64,
    pub org_id: i64,
    pub org_slug: String,
    pub slug: String,
    pub name: String,
    pub platform: Option<String>,
    pub event_retention_days: i64,
    pub minidump_retention_days: i64,
    pub settings: serde_json::Value,
}

const PROJECT_COLS: &str = "p.id, p.org_id, o.slug, p.slug, p.name, p.platform, p.event_retention_days, p.minidump_retention_days, p.settings";

fn project_from_row(r: &rusqlite::Row) -> rusqlite::Result<ProjectRow> {
    Ok(ProjectRow {
        id: r.get(0)?,
        org_id: r.get(1)?,
        org_slug: r.get(2)?,
        slug: r.get(3)?,
        name: r.get(4)?,
        platform: r.get(5)?,
        event_retention_days: r.get(6)?,
        minidump_retention_days: r.get(7)?,
        settings: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
    })
}

pub fn project_by_id(conn: &Connection, id: i64) -> rusqlite::Result<Option<ProjectRow>> {
    conn.query_row(
        &format!("SELECT {PROJECT_COLS} FROM projects p JOIN organizations o ON o.id = p.org_id WHERE p.id = ?"),
        [id],
        project_from_row,
    )
    .optional()
}

pub fn project_by_slug(conn: &Connection, org: &str, slug: &str) -> rusqlite::Result<Option<ProjectRow>> {
    conn.query_row(
        &format!(
            "SELECT {PROJECT_COLS} FROM projects p JOIN organizations o ON o.id = p.org_id WHERE o.slug = ? AND p.slug = ?"
        ),
        params![org, slug],
        project_from_row,
    )
    .optional()
}

pub fn projects_of_org(conn: &Connection, org: &str) -> rusqlite::Result<Vec<ProjectRow>> {
    let mut st = conn.prepare(&format!(
        "SELECT {PROJECT_COLS} FROM projects p JOIN organizations o ON o.id = p.org_id WHERE o.slug = ? ORDER BY p.slug"
    ))?;
    st.query_map([org], project_from_row)?.collect()
}

/// An active DSN key: (project id, key id, rate limit count, rate limit window seconds).
#[derive(Debug, Clone)]
pub struct KeyRow {
    pub project_id: i64,
    pub key_id: i64,
    pub rate_limit_count: Option<i64>,
    pub rate_limit_window: Option<i64>,
}

pub fn key_by_public_key(conn: &Connection, public_key: &str) -> rusqlite::Result<Option<KeyRow>> {
    conn.query_row(
        "SELECT project_id, id, rate_limit_count, rate_limit_window FROM project_keys WHERE public_key = ? AND is_active = 1",
        [public_key],
        |r| {
            Ok(KeyRow {
                project_id: r.get(0)?,
                key_id: r.get(1)?,
                rate_limit_count: r.get(2)?,
                rate_limit_window: r.get(3)?,
            })
        },
    )
    .optional()
}

/// Random lowercase hex string of `bytes` bytes.
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::fill(&mut buf[..]);
    hex::encode(buf)
}

pub fn create_org(conn: &Connection, slug: &str, name: &str) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO organizations (slug, name, created_at) VALUES (?, ?, ?)",
        params![slug, name, now_s()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn create_project(conn: &Connection, org_id: i64, slug: &str, name: &str, platform: Option<&str>) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO projects (org_id, slug, name, platform, created_at) VALUES (?, ?, ?, ?, ?)",
        params![org_id, slug, name, platform, now_s()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Creates a DSN key; returns (id, public key).
pub fn create_key(conn: &Connection, project_id: i64, label: &str) -> rusqlite::Result<(i64, String)> {
    let public = random_hex(16);
    conn.execute(
        "INSERT INTO project_keys (project_id, public_key, secret_key, label, created_at) VALUES (?, ?, ?, ?, ?)",
        params![project_id, public, random_hex(16), label, now_s()],
    )?;
    Ok((conn.last_insert_rowid(), public))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_and_creates_project() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.lock();
        let org = create_org(&conn, "studio", "Studio").unwrap();
        let p = create_project(&conn, org, "game", "Game", Some("unity")).unwrap();
        let (_, key) = create_key(&conn, p, "Default").unwrap();
        assert_eq!(key.len(), 32);
        let k = key_by_public_key(&conn, &key).unwrap().unwrap();
        assert_eq!(k.project_id, p);
        let pr = project_by_slug(&conn, "studio", "game").unwrap().unwrap();
        assert_eq!(pr.id, p);
        assert_eq!(pr.event_retention_days, 90);
        assert!(key_by_public_key(&conn, "nope").unwrap().is_none());
    }

    #[test]
    fn migrations_reach_latest() {
        let db = Db::open_in_memory().unwrap();
        let v: i64 = db.lock().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA.len() as i64);
    }

    #[test]
    fn pack_roundtrip() {
        let v = serde_json::json!({"a": [1, 2, 3], "b": "x".repeat(1000)});
        let p = pack(&v);
        assert!(p.len() < 200);
        assert_eq!(unpack(&p).unwrap(), v);
    }
}
