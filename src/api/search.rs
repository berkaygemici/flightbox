//! Issue search: a subset of Sentry's search syntax
//! (<https://docs.sentry.io/concepts/search/>) compiled to SQL over the `issues` table.
//!
//! `is:unresolved|resolved|ignored|archived|regressed|new|ongoing|escalating|crash`,
//! `level:`, `release:` (`latest`), `environment:`, `firstRelease:`, `age:-24h`, `lastSeen:-1h`,
//! `timesSeen:>10`, `userCount:>5`, `has:<tag>`, `issue:<SHORT-ID>`, any other `key:value` is a
//! tag; `!` negates, `*` is a wildcard, quotes keep spaces; remaining words match title/culprit.

use rusqlite::types::Value as SqlValue;

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub negated: bool,
    pub key: Option<String>,
    pub value: String,
}

/// Splits a query into tokens, honouring double quotes.
pub fn tokenize(q: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = q.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut raw = String::new();
        let mut in_quotes = false;
        while let Some(&c) = chars.peek() {
            if c == '"' {
                in_quotes = !in_quotes;
                chars.next();
                continue;
            }
            if c.is_whitespace() && !in_quotes {
                break;
            }
            raw.push(c);
            chars.next();
        }
        let (negated, body) = match raw.strip_prefix('!') {
            Some(b) => (true, b.to_string()),
            None => (false, raw.clone()),
        };
        match body.split_once(':') {
            Some((k, v)) if !k.is_empty() && !k.contains(' ') => out.push(Token {
                negated,
                key: Some(k.to_string()),
                value: v.to_string(),
            }),
            _ => out.push(Token {
                negated: false,
                key: None,
                value: raw,
            }),
        }
    }
    out
}

/// `-24h` / `24h` / `14d` → seconds.
fn relative_secs(v: &str) -> Option<i64> {
    let v = v.trim_start_matches(['-', '+', '<', '>', '=']);
    if v.is_empty() {
        return None;
    }
    let (n, unit) = v.split_at(v.len() - 1);
    let n: i64 = n.parse().ok()?;
    Some(match unit {
        "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        "d" => n * 86400,
        "w" => n * 7 * 86400,
        _ => return None,
    })
}

fn numeric(v: &str) -> Option<(&'static str, i64)> {
    let (op, rest) = if let Some(r) = v.strip_prefix(">=") {
        (">=", r)
    } else if let Some(r) = v.strip_prefix("<=") {
        ("<=", r)
    } else if let Some(r) = v.strip_prefix('>') {
        (">", r)
    } else if let Some(r) = v.strip_prefix('<') {
        ("<", r)
    } else {
        ("=", v)
    };
    Some((op, rest.parse().ok()?))
}

fn like(v: &str) -> String {
    v.replace('%', "\\%").replace('_', "\\_").replace('*', "%")
}

/// Crockford base32 as Sentry uses for short ids (`sentry/utils/numbers.py`).
pub const BASE32: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

pub fn base32_encode(mut n: i64) -> String {
    if n <= 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(BASE32[(n % 32) as usize]);
        n /= 32;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

pub fn base32_decode(s: &str) -> Option<i64> {
    let s = s.to_uppercase().replace('O', "0").replace(['I', 'L'], "1");
    let mut n: i64 = 0;
    for c in s.bytes() {
        let d = BASE32.iter().position(|b| *b == c)? as i64;
        n = n.checked_mul(32)?.checked_add(d)?;
    }
    Some(n)
}

/// `MY-GAME-1A` for project slug `my-game` and short id 42.
pub fn short_id(project_slug: &str, n: i64) -> String {
    format!("{}-{}", project_slug.to_uppercase(), base32_encode(n))
}

/// Parses `SLUG-ID` → (slug, number).
pub fn parse_short_id(s: &str) -> Option<(String, i64)> {
    let (slug, id) = s.rsplit_once('-')?;
    Some((slug.to_lowercase(), base32_decode(id)?))
}

/// SQL `WHERE` fragments (joined with AND) and their parameters, over table alias `i`.
#[derive(Debug, Default)]
pub struct Compiled {
    pub clauses: Vec<String>,
    pub params: Vec<SqlValue>,
}

impl Compiled {
    fn push(&mut self, negated: bool, clause: String, params: Vec<SqlValue>) {
        self.clauses.push(if negated { format!("NOT ({clause})") } else { clause });
        self.params.extend(params);
    }
}

/// Compiles tokens. `now` is unix seconds; `latest_release` resolves `release:latest`.
pub fn compile(tokens: &[Token], now: i64, latest_release: Option<&str>) -> Result<Compiled, String> {
    let mut c = Compiled::default();
    for t in tokens {
        let Some(key) = t.key.as_deref() else {
            let p = format!("%{}%", like(&t.value));
            c.push(
                false,
                "(i.title LIKE ? ESCAPE '\\' OR i.culprit LIKE ? ESCAPE '\\')".into(),
                vec![p.clone().into(), p.into()],
            );
            continue;
        };
        let v = t.value.as_str();
        match key {
            "is" => {
                let clause = match v {
                    "unresolved" => "i.status = 'unresolved'",
                    "resolved" => "i.status = 'resolved'",
                    "ignored" | "archived" | "muted" => "i.status = 'ignored'",
                    "regressed" => "i.status = 'unresolved' AND i.substatus = 'regressed'",
                    "new" => "i.status = 'unresolved' AND i.substatus = 'new'",
                    "ongoing" => "i.status = 'unresolved' AND i.substatus = 'ongoing'",
                    "escalating" => "i.status = 'unresolved' AND i.substatus = 'escalating'",
                    "crash" | "fatal" => "i.is_crash = 1",
                    "assigned" => "i.assignee_id IS NOT NULL",
                    "unassigned" => "i.assignee_id IS NULL",
                    "for_review" | "linked" | "unlinked" | "bookmarked" => continue,
                    other => return Err(format!("unsupported is:{other}")),
                };
                c.push(t.negated, clause.into(), vec![]);
            }
            "level" => c.push(t.negated, "i.level = ?".into(), vec![v.to_lowercase().into()]),
            // `assigned:me` is rewritten to `assigned:user:<id>` by the caller, which knows who "me" is.
            "assigned" | "assigned_to" => match v {
                "none" | "[none]" => c.push(t.negated, "i.assignee_id IS NULL".into(), vec![]),
                _ => {
                    let raw = v.strip_prefix("user:").unwrap_or(v);
                    match raw.parse::<i64>() {
                        Ok(id) => c.push(t.negated, "i.assignee_id = ?".into(), vec![id.into()]),
                        Err(_) => c.push(
                            t.negated,
                            // Plain `?`s: numbered ones would clash with the other clauses' parameters.
                            "i.assignee_id = (SELECT id FROM users WHERE lower(email) = lower(?) OR lower(name) = lower(?) ORDER BY id LIMIT 1)".into(),
                            vec![raw.to_string().into(), raw.to_string().into()],
                        ),
                    }
                }
            },
            "issue.priority" | "priority" => {
                let values: Vec<String> = v.trim_matches(['[', ']']).split(',').map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect();
                if values.iter().any(|x| !matches!(x.as_str(), "high" | "medium" | "low")) {
                    return Err(format!("priority is high, medium or low, not {v}"));
                }
                let marks = vec!["?"; values.len()].join(", ");
                c.push(
                    t.negated,
                    format!("{} IN ({marks})", crate::api::issues::DEFAULT_PRIORITY_SQL),
                    values.into_iter().map(Into::into).collect(),
                );
            }
            "firstRelease" | "first_release" => c.push(t.negated, "i.first_release = ?".into(), vec![v.to_string().into()]),
            "age" | "firstSeen" | "first_seen" | "lastSeen" | "last_seen" => {
                let secs = relative_secs(v).ok_or_else(|| format!("bad duration {v}"))?;
                let col = if matches!(key, "lastSeen" | "last_seen") { "i.last_seen" } else { "i.first_seen" };
                // `-24h`: within the last 24h; `+24h`: older than that.
                let op = if v.starts_with('+') || v.starts_with('<') { "<" } else { ">=" };
                c.push(t.negated, format!("{col} {op} ?"), vec![(now - secs).into()]);
            }
            "timesSeen" | "times_seen" | "userCount" | "user_count" => {
                let (op, n) = numeric(v).ok_or_else(|| format!("bad number {v}"))?;
                let col = if key.starts_with("times") { "i.times_seen" } else { "i.users_seen" };
                c.push(t.negated, format!("{col} {op} ?"), vec![n.into()]);
            }
            "issue" => {
                let (_, n) = parse_short_id(v).ok_or_else(|| format!("bad issue id {v}"))?;
                c.push(t.negated, "i.short_id = ?".into(), vec![n.into()]);
            }
            "has" => c.push(
                t.negated,
                "EXISTS (SELECT 1 FROM issue_tags t WHERE t.issue_id = i.id AND t.key = ?)".into(),
                vec![v.to_string().into()],
            ),
            _ => {
                let key = match key {
                    "user.id" => "user",
                    "os.name" | "os" | "device" | "release" | "environment" | "user" => key,
                    other => other.trim_start_matches("tags[").trim_end_matches(']'),
                };
                let value = if key == "release" && v == "latest" { latest_release.unwrap_or(v) } else { v };
                let value = if key == "user" && !value.contains(':') { format!("id:{value}") } else { value.to_string() };
                if value.contains('*') {
                    c.push(
                        t.negated,
                        "EXISTS (SELECT 1 FROM issue_tags t WHERE t.issue_id = i.id AND t.key = ? AND t.value LIKE ? ESCAPE '\\')".into(),
                        vec![key.to_string().into(), like(&value).into()],
                    );
                } else {
                    c.push(
                        t.negated,
                        "EXISTS (SELECT 1 FROM issue_tags t WHERE t.issue_id = i.id AND t.key = ? AND t.value = ?)".into(),
                        vec![key.to_string().into(), value.into()],
                    );
                }
            }
        }
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        let t = tokenize(r#"is:unresolved !level:info release:"game@1.0 beta" door open"#);
        assert_eq!(t.len(), 5);
        assert_eq!(t[1], Token { negated: true, key: Some("level".into()), value: "info".into() });
        assert_eq!(t[2].value, "game@1.0 beta");
        assert_eq!(t[3], Token { negated: false, key: None, value: "door".into() });
    }

    #[test]
    fn short_ids_like_sentry() {
        assert_eq!(base32_encode(1), "1");
        assert_eq!(base32_encode(42), "1A");
        assert_eq!(base32_decode("1A"), Some(42));
        assert_eq!(short_id("my-game", 20), "MY-GAME-M");
        assert_eq!(parse_short_id("MY-GAME-1A"), Some(("my-game".into(), 42)));
        assert_eq!(base32_decode("1O"), Some(32));
    }

    #[test]
    fn compiles() {
        let c = compile(&tokenize("is:unresolved level:fatal age:-24h timesSeen:>10 release:latest door"), 100_000, Some("g@2")).unwrap();
        assert_eq!(c.clauses.len(), 6);
        assert!(c.clauses[2].contains("first_seen >="));
        assert!(compile(&tokenize("is:weird"), 0, None).is_err());
    }
}
