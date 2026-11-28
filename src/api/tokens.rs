//! API tokens in the formats `sentry-cli` recognizes (`src/utils/auth_token/` in sentry-cli):
//!
//! * user tokens: `sntryu_<64 hex>`;
//! * organization tokens: `sntrys_<base64 JSON payload>_<base64 32-byte secret>`, where the payload
//!   carries the server URL and the organization. sentry-cli takes the URL from the token over any
//!   configured one, so a build that only swaps `SENTRY_AUTH_TOKEN` talks to flightbox.
//!
//! Only a SHA-256 of each token is stored.

use base64::Engine;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::db::{now_s, random_hex};

/// Scopes granted to admin user tokens (Sentry scope names).
pub const ALL_SCOPES: &str = "org:read org:write org:admin org:ci project:read project:write project:admin project:releases event:read event:write event:admin member:read";
/// Scopes of organization tokens, as in Sentry: CI tasks only.
pub const ORG_TOKEN_SCOPES: &str = "org:ci project:releases project:read org:read";

pub fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn hint(token: &str) -> String {
    let tail: String = token.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{}…{}", &token[..token.len().min(7)], tail)
}

pub fn create_token(conn: &Connection, user_id: Option<i64>, name: &str, scopes: &str) -> rusqlite::Result<String> {
    let token = format!("sntryu_{}", random_hex(32));
    conn.execute(
        "INSERT INTO api_tokens (user_id, token_hash, token_hint, name, scopes, kind, created_at) VALUES (?, ?, ?, ?, ?, 'user', ?)",
        params![user_id, hash(&token), hint(&token), name, scopes, now_s()],
    )?;
    Ok(token)
}

/// An organization token for CI. `url` is the public base URL embedded for sentry-cli.
pub fn create_org_token(conn: &Connection, org_slug: &str, url: &str, name: &str) -> rusqlite::Result<String> {
    let payload = json!({ "iat": now_s(), "url": url, "region_url": url, "org": org_slug });
    let b64 = base64::engine::general_purpose::STANDARD.encode(payload.to_string());
    let mut secret = [0u8; 32];
    rand::fill(&mut secret);
    let token = format!("sntrys_{b64}_{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(secret));
    conn.execute(
        "INSERT INTO api_tokens (user_id, token_hash, token_hint, name, scopes, kind, created_at) VALUES (NULL, ?, ?, ?, ?, ?, ?)",
        params![hash(&token), hint(&token), name, ORG_TOKEN_SCOPES, format!("org:{org_slug}"), now_s()],
    )?;
    Ok(token)
}

#[derive(Debug, Clone)]
pub struct TokenInfo {
    pub id: i64,
    pub user_id: Option<i64>,
    pub scopes: Vec<String>,
    /// For organization tokens: the only organization they may touch.
    pub org: Option<String>,
}

impl TokenInfo {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
}

pub fn verify(conn: &Connection, raw: &str) -> rusqlite::Result<Option<TokenInfo>> {
    let info = conn
        .query_row(
            "SELECT id, user_id, scopes, kind, expires_at FROM api_tokens WHERE token_hash = ?",
            [hash(raw.trim())],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((id, user_id, scopes, kind, expires)) = info else { return Ok(None) };
    if expires.is_some_and(|e| e < now_s()) {
        return Ok(None);
    }
    conn.execute("UPDATE api_tokens SET last_used_at = ? WHERE id = ?", params![now_s(), id])?;
    Ok(Some(TokenInfo {
        id,
        user_id,
        scopes: scopes.split_whitespace().map(str::to_string).collect(),
        org: kind.strip_prefix("org:").map(str::to_string),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn user_and_org_tokens() {
        let db = Db::open_in_memory().unwrap();
        let c = db.lock();
        let t = create_token(&c, None, "cli", ALL_SCOPES).unwrap();
        assert!(t.starts_with("sntryu_") && t.len() == 7 + 64);
        let i = verify(&c, &t).unwrap().unwrap();
        assert!(i.has_scope("project:releases"));
        assert!(i.org.is_none());
        assert!(verify(&c, "sntryu_nope").unwrap().is_none());

        let o = create_org_token(&c, "sefik-studios", "https://crash.example.com", "build").unwrap();
        let parts: Vec<&str> = o.split('_').collect();
        assert_eq!(parts.len(), 3);
        let payload: serde_json::Value =
            serde_json::from_slice(&base64::engine::general_purpose::STANDARD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(payload["url"], "https://crash.example.com");
        assert_eq!(payload["org"], "sefik-studios");
        assert_eq!(base64::engine::general_purpose::STANDARD_NO_PAD.decode(parts[2]).unwrap().len(), 32);
        assert_eq!(verify(&c, &o).unwrap().unwrap().org.as_deref(), Some("sefik-studios"));
    }
}
