//! Client authentication on the ingest endpoints.
//!
//! An SDK proves which project it writes to with the DSN's public key. It can arrive in the
//! `X-Sentry-Auth` header, an `Authorization: Sentry ...` header, HTTP basic auth (key as user name),
//! `sentry_key=` in the query string, or (envelopes only) the `dsn` in the envelope header. Exactly
//! one of the request-level sources may be present. Order and rules follow Relay
//! (`relay-server/src/extractors/request_meta.rs`, `auth_from_parts`).

use axum::http::{HeaderMap, header};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientAuth {
    pub public_key: String,
    pub client: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("missing authorization information")]
    Missing,
    #[error("multiple authorization payloads detected")]
    Multiple,
    #[error("bad sentry auth header")]
    BadHeader,
    #[error("bad DSN")]
    BadDsn,
}

/// Parses `Sentry sentry_key=abc, sentry_version=7, sentry_client=foo/1.0`.
pub fn parse_auth_header(value: &str) -> Result<ClientAuth, AuthError> {
    let rest = value
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("sentry "))
        .map(|_| &value[7..])
        .ok_or(AuthError::BadHeader)?;
    from_pairs(rest.split(',').filter_map(|pair| {
        let (k, v) = pair.trim().split_once('=')?;
        Some((k.trim().to_string(), v.trim().to_string()))
    }))
    .ok_or(AuthError::BadHeader)
}

fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Option<ClientAuth> {
    let mut auth = ClientAuth {
        public_key: String::new(),
        client: None,
        version: None,
    };
    for (k, v) in pairs {
        let k = k.strip_prefix("sentry_").unwrap_or(&k);
        match k {
            "key" => auth.public_key = v,
            "client" => auth.client = Some(v),
            "version" => auth.version = Some(v),
            _ => {}
        }
    }
    (!auth.public_key.is_empty()).then_some(auth)
}

fn sentry_header<'a>(headers: &'a HeaderMap, name: impl header::AsHeaderName) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .filter(|h| h.len() >= 7 && h[..7].eq_ignore_ascii_case("sentry "))
}

/// Request-level auth. Returns `Err(Missing)` when none is present, so the caller can fall back to
/// the envelope header's DSN.
pub fn from_request(headers: &HeaderMap, query: Option<&str>) -> Result<ClientAuth, AuthError> {
    let mut found: Option<ClientAuth> = None;
    let mut put = |a: ClientAuth| -> Result<(), AuthError> {
        if found.is_some() {
            return Err(AuthError::Multiple);
        }
        found = Some(a);
        Ok(())
    };

    if let Some(h) = sentry_header(headers, "x-sentry-auth") {
        put(parse_auth_header(h)?)?;
    }
    if let Some(h) = sentry_header(headers, header::AUTHORIZATION) {
        put(parse_auth_header(h)?)?;
    }
    if let Some(basic) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .filter(|x| x.len() >= 6 && x[..6].eq_ignore_ascii_case("basic "))
        .and_then(|x| base64_decode(x[6..].trim()))
        .and_then(|d| String::from_utf8(d).ok())
        .and_then(|d| d.split_once(':').map(|(k, _)| k.to_string()))
        .filter(|k| !k.is_empty())
    {
        put(ClientAuth {
            public_key: basic,
            client: None,
            version: None,
        })?;
    }
    let query = query.unwrap_or_default();
    if query.contains("sentry_") {
        let pairs = form_urlencoded_pairs(query);
        let auth = from_pairs(pairs.into_iter().filter(|(k, _)| k.starts_with("sentry_")))
            .ok_or(AuthError::BadHeader)?;
        put(auth)?;
    }
    found.ok_or(AuthError::Missing)
}

/// A parsed DSN: `{scheme}://{public_key}[:{secret}]@{host}[:{port}]/{path/}{project_id}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dsn {
    pub public_key: String,
    pub project_id: String,
}

pub fn parse_dsn(dsn: &str) -> Result<Dsn, AuthError> {
    let (_, rest) = dsn.split_once("://").ok_or(AuthError::BadDsn)?;
    let (userinfo, hostpath) = rest.rsplit_once('@').ok_or(AuthError::BadDsn)?;
    let public_key = userinfo.split(':').next().unwrap_or("").to_string();
    let path = hostpath.split_once('/').map(|(_, p)| p).unwrap_or("");
    let project_id = path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
    if public_key.is_empty() || project_id.is_empty() {
        return Err(AuthError::BadDsn);
    }
    Ok(Dsn {
        public_key,
        project_id,
    })
}

fn form_urlencoded_pairs(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            Some((percent_decode(k)?, percent_decode(v)?))
        })
        .collect()
}

pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for &c in s.as_bytes() {
        if c == b'=' {
            break;
        }
        let v = T.iter().position(|&t| t == c)? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn header_auth() {
        let a = parse_auth_header(
            "Sentry sentry_version=7, sentry_client=sentry.dotnet.unity/4.8.0, sentry_key=abc123",
        )
        .unwrap();
        assert_eq!(a.public_key, "abc123");
        assert_eq!(a.client.as_deref(), Some("sentry.dotnet.unity/4.8.0"));
        assert_eq!(a.version.as_deref(), Some("7"));
    }

    #[test]
    fn header_without_key_is_bad() {
        assert_eq!(parse_auth_header("Sentry sentry_version=7"), Err(AuthError::BadHeader));
        assert_eq!(parse_auth_header("Bearer x"), Err(AuthError::BadHeader));
    }

    #[test]
    fn query_auth() {
        let h = HeaderMap::new();
        let a = from_request(&h, Some("sentry_key=k1&sentry_version=7")).unwrap();
        assert_eq!(a.public_key, "k1");
    }

    #[test]
    fn missing_and_multiple() {
        let mut h = HeaderMap::new();
        assert_eq!(from_request(&h, None), Err(AuthError::Missing));
        h.insert("x-sentry-auth", HeaderValue::from_static("Sentry sentry_key=a"));
        assert_eq!(from_request(&h, Some("sentry_key=b")), Err(AuthError::Multiple));
    }

    #[test]
    fn basic_auth() {
        let mut h = HeaderMap::new();
        // "pubkey:" base64
        h.insert("authorization", HeaderValue::from_static("Basic cHVia2V5Og=="));
        assert_eq!(from_request(&h, None).unwrap().public_key, "pubkey");
    }

    #[test]
    fn dsn() {
        let d = parse_dsn("https://e12d836b15bb49d7bbf99e64295d995b:@sentry.io/42").unwrap();
        assert_eq!(d.public_key, "e12d836b15bb49d7bbf99e64295d995b");
        assert_eq!(d.project_id, "42");
        let d = parse_dsn("http://key@127.0.0.1:8899/sub/path/7").unwrap();
        assert_eq!(d.project_id, "7");
        assert!(parse_dsn("http://127.0.0.1/1").is_err());
    }

    #[test]
    fn percent() {
        assert_eq!(percent_decode("a%2Fb+c").as_deref(), Some("a/b c"));
        assert_eq!(percent_decode("%zz"), None);
    }
}
