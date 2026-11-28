//! Retention: minidumps expire before their events, events after the project's retention, and
//! issues with no event left go with them.

mod common;

use common::{TestApp, fixture};

#[tokio::test]
async fn old_data_is_removed() {
    let t = TestApp::new();
    t.send_envelope(fixture("crashlab-mac/exception.envelope")).await;
    t.send_envelope(fixture("crashlab-mac/nullref.envelope")).await;
    t.drain().await;
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM issues"), 2);

    // A minidump stored for the first event, already past its expiry.
    let dump = t.dir.join("old.dmp");
    std::fs::write(&dump, b"MDMP").unwrap();
    {
        let c = t.app.db.lock();
        let eid: String = c.query_row("SELECT event_id FROM events ORDER BY id LIMIT 1", [], |r| r.get(0)).unwrap();
        c.execute(
            "INSERT INTO attachments (project_id, event_id, name, attachment_type, size, sha1, path, created_at, expires_at)
             VALUES (?, ?, 'minidump.dmp', 'event.minidump', 4, 'x', ?, 0, 1)",
            rusqlite::params![t.project_id, eid, dump.to_string_lossy()],
        )
        .unwrap();
        // The second event is older than the project's 90 days.
        c.execute(
            "UPDATE events SET timestamp = (strftime('%s','now') - 100 * 86400) * 1000 WHERE id = (SELECT MAX(id) FROM events)",
            [],
        )
        .unwrap();
        c.execute("UPDATE issues SET last_seen = strftime('%s','now') - 100 * 86400 WHERE id = (SELECT issue_id FROM events WHERE id = (SELECT MAX(id) FROM events))", [])
            .unwrap();
    }
    flightbox::retention::run(&t.app).await.unwrap();

    assert!(!dump.exists(), "the minidump file is deleted");
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM attachments"), 0);
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM events"), 1, "the recent event stays");
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM issues"), 1, "the issue with no event left is gone");
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM issue_tags WHERE issue_id NOT IN (SELECT id FROM issues)"), 0);
}
