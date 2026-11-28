//! First-run setup: organization, project, DSN key, admin user and tokens.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::db::{Db, create_key, create_org, create_project, now_s};

use super::tokens::{ALL_SCOPES, create_org_token, create_token};

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    use argon2::password_hash::PasswordHasher;
    Ok(argon2::Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    use argon2::password_hash::PasswordVerifier;
    argon2::password_hash::phc::PasswordHash::new(hash)
        .map(|h| argon2::Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

/// The DSN of a key, for a server reachable at `base_url`.
pub fn dsn(base_url: &str, public_key: &str, project_id: i64) -> String {
    let (scheme, rest) = base_url.split_once("://").unwrap_or(("http", base_url));
    format!("{scheme}://{public_key}@{}/{project_id}", rest.trim_end_matches('/'))
}

/// Idempotent: existing organization/project are reused; a new DSN key and tokens are created
/// only on first run.
pub fn init(db: &Db, org_slug: &str, project_slug: &str, email: Option<&str>, password: Option<&str>, public_url: Option<&str>) -> anyhow::Result<Value> {
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    let org_id = match tx.query_row("SELECT id FROM organizations WHERE slug = ?", [org_slug], |r| r.get::<_, i64>(0)).optional()? {
        Some(id) => id,
        None => create_org(&tx, org_slug, org_slug)?,
    };
    let (project_id, created) = match tx
        .query_row("SELECT id FROM projects WHERE org_id = ? AND slug = ?", params![org_id, project_slug], |r| r.get::<_, i64>(0))
        .optional()?
    {
        Some(id) => (id, false),
        None => (create_project(&tx, org_id, project_slug, project_slug, Some("unity"))?, true),
    };
    let public_key = if created {
        create_key(&tx, project_id, "Default")?.1
    } else {
        tx.query_row("SELECT public_key FROM project_keys WHERE project_id = ? ORDER BY id LIMIT 1", [project_id], |r| r.get(0))?
    };
    let base = public_url.unwrap_or("http://127.0.0.1:8899");
    let mut out = json!({
        "organization": org_slug,
        "project": project_slug,
        "project_id": project_id,
        "dsn": dsn(base, &public_key, project_id),
    });
    if let Some(email) = email {
        let user_id = match tx.query_row("SELECT id FROM users WHERE email = ?", [email], |r| r.get::<_, i64>(0)).optional()? {
            Some(id) => id,
            None => {
                let ph = match password {
                    Some(p) => Some(hash_password(p)?),
                    None => None,
                };
                tx.execute(
                    "INSERT INTO users (email, name, password_hash, is_admin, created_at) VALUES (?, ?, ?, 1, ?)",
                    params![email, email.split('@').next().unwrap_or(email), ph, now_s()],
                )?;
                let id = tx.last_insert_rowid();
                out["user_token"] = json!(create_token(&tx, Some(id), "init", ALL_SCOPES)?);
                id
            }
        };
        out["user_id"] = json!(user_id);
    }
    if created {
        out["org_token"] = json!(create_org_token(&tx, org_slug, base, "build")?);
    }
    tx.commit()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_is_idempotent() {
        let db = Db::open_in_memory().unwrap();
        let a = init(&db, "sefik-studios", "dude-trust-me", Some("a@b.c"), Some("pw"), Some("https://crash.example.com")).unwrap();
        assert!(a["dsn"].as_str().unwrap().starts_with("https://"));
        assert!(a["dsn"].as_str().unwrap().ends_with("@crash.example.com/1"));
        assert!(a["user_token"].as_str().unwrap().starts_with("sntryu_"));
        assert!(a["org_token"].as_str().unwrap().starts_with("sntrys_"));
        let b = init(&db, "sefik-studios", "dude-trust-me", Some("a@b.c"), None, Some("https://crash.example.com")).unwrap();
        assert_eq!(a["dsn"], b["dsn"]);
        assert!(b.get("user_token").is_none());
        let h: String = db.lock().query_row("SELECT password_hash FROM users", [], |r| r.get(0)).unwrap();
        assert!(verify_password("pw", &h));
        assert!(!verify_password("nope", &h));
    }
}
