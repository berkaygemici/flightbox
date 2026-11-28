//! Inbound filters: events a project does not want, dropped before any processing and counted as
//! `filtered`. The two Relay has that apply to games (relay-filter/src/releases.rs and
//! error_messages.rs): release patterns and error message patterns, glob-matched without regard
//! to case. Outcome reasons are Relay's `release-version` and `error-message`
//! (relay-filter/src/common.rs).
//!
//! Project settings: `{"inbound_filters": {"releases": ["*-dev", "1.0.*"], "error_messages": ["*SocketException*"]}}`.

use serde_json::Value;

#[derive(Debug, Default, Clone)]
pub struct InboundFilters {
    releases: Vec<String>,
    error_messages: Vec<String>,
}

pub const MAX_PATTERNS: usize = 100;

/// Validates the `inbound_filters` settings object from the API; returns it normalized.
pub fn validate(v: &Value) -> Result<Value, String> {
    let obj = v.as_object().ok_or("inbound_filters must be an object")?;
    let mut out = serde_json::Map::new();
    for (k, list) in obj {
        if k != "releases" && k != "error_messages" {
            return Err(format!("unknown inbound filter {k}"));
        }
        let items = list.as_array().ok_or_else(|| format!("{k} must be a list of patterns"))?;
        let mut clean = Vec::new();
        for p in items {
            let p = p.as_str().ok_or_else(|| format!("{k} must be a list of strings"))?.trim();
            if p.is_empty() {
                continue;
            }
            if p.chars().count() > 300 {
                return Err(format!("pattern too long: {p}"));
            }
            clean.push(Value::String(p.to_string()));
        }
        if clean.len() > MAX_PATTERNS {
            return Err(format!("at most {MAX_PATTERNS} patterns per filter"));
        }
        out.insert(k.clone(), Value::Array(clean));
    }
    Ok(Value::Object(out))
}

impl InboundFilters {
    pub fn from_project_settings(settings: &Value) -> Self {
        let list = |k: &str| -> Vec<String> {
            settings
                .pointer(&format!("/inbound_filters/{k}"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_lowercase).collect())
                .unwrap_or_default()
        };
        InboundFilters { releases: list("releases"), error_messages: list("error_messages") }
    }

    pub fn is_empty(&self) -> bool {
        self.releases.is_empty() && self.error_messages.is_empty()
    }

    /// The reason an event is filtered, or None to keep it. `release` is the event's release, or
    /// the envelope's when the event has none.
    pub fn check(&self, event: &Value, release: Option<&str>) -> Option<&'static str> {
        if let Some(r) = event.get("release").and_then(Value::as_str).or(release)
            && self.releases.iter().any(|p| glob(p, &r.to_lowercase()))
        {
            return Some("release-version");
        }
        if !self.error_messages.is_empty() && messages(event).iter().any(|m| self.error_messages.iter().any(|p| glob(p, &m.to_lowercase()))) {
            return Some("error-message");
        }
        None
    }
}

/// What Relay matches error message patterns against: the log message (formatted first), and each
/// exception as `Type: value`, `Type` or `value` (relay-filter/src/error_messages.rs).
fn messages(event: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let log = event.get("logentry").or_else(|| event.get("sentry.interfaces.Message"));
    match log {
        Some(l) => {
            if let Some(m) = l.get("formatted").and_then(Value::as_str).or_else(|| l.get("message").and_then(Value::as_str)) {
                out.push(m.to_string());
            }
        }
        None => {
            if let Some(m) = event.get("message").and_then(|m| m.as_str().or_else(|| m.get("formatted").and_then(Value::as_str))) {
                out.push(m.to_string());
            }
        }
    }
    let values = event.pointer("/exception/values").or_else(|| event.get("exception")).and_then(Value::as_array);
    for x in values.into_iter().flatten() {
        let ty = x.get("type").and_then(Value::as_str).unwrap_or("");
        let value = x.get("value").and_then(Value::as_str).unwrap_or("");
        out.push(match (ty, value) {
            ("", v) => v.to_string(),
            (t, "") => t.to_string(),
            (t, v) => format!("{t}: {v}"),
        });
    }
    out
}

/// `*` matches any run of characters, `?` one character; everything else is literal. Both sides
/// are already lowercase.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // Iterative matching with backtracking to the last `*`: linear in practice, no recursion.
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn globs() {
        assert!(glob("*", ""));
        assert!(glob("1.0.*", "1.0.3"));
        assert!(!glob("1.0.*", "1.1.0"));
        assert!(glob("*socketexception*", "system.net.sockets.socketexception: connection reset"));
        assert!(glob("my-game@0.3?.*", "my-game@0.38.1"));
        assert!(!glob("abc", "abcd"));
        assert!(glob("a*b*c", "axxbyyc"));
        assert!(!glob("a*b*c", "axxbyy"));
    }

    #[test]
    fn filters_by_release_and_message_like_relay() {
        let f = InboundFilters::from_project_settings(&json!({"inbound_filters": {
            "releases": ["*-dev", "My Game@0.37.*"],
            "error_messages": ["*Dissonance did not connect*", "AppHang"],
        }}));
        let ev = |release: &str, ty: &str, value: &str| json!({"release": release, "exception": {"values": [{"type": ty, "value": value}]}});
        assert_eq!(f.check(&ev("My Game@0.37.0", "X", "y"), None), Some("release-version"));
        assert_eq!(f.check(&ev("my game@0.38.1-DEV", "X", "y"), None), Some("release-version"), "case does not matter");
        assert_eq!(f.check(&ev("My Game@0.38.1", "System.TimeoutException", "Dissonance did not connect over the game session"), None), Some("error-message"));
        assert_eq!(f.check(&ev("My Game@0.38.1", "AppHang", ""), None), Some("error-message"), "a type alone");
        assert_eq!(f.check(&ev("My Game@0.38.1", "AppHang", "App hung for 5 s"), None), None, "Type: value does not equal the type");
        assert_eq!(f.check(&json!({"logentry": {"formatted": "Dissonance did not connect, retrying"}}), Some("My Game@0.38.1")), Some("error-message"));
        assert_eq!(f.check(&json!({"message": "fine"}), Some("1.0-dev")), Some("release-version"), "the envelope's release counts");
        assert!(InboundFilters::default().is_empty());
    }

    #[test]
    fn validation() {
        assert_eq!(validate(&json!({"releases": [" a ", ""]})).unwrap(), json!({"releases": ["a"]}));
        assert!(validate(&json!({"browsers": []})).is_err());
        assert!(validate(&json!({"releases": "a"})).is_err());
    }
}
