//! Server-side data scrubbing, applied before anything is stored.
//!
//! Defaults follow Sentry's "data scrubber" and "scrub IP addresses" options
//! (<https://docs.sentry.io/security-legal-pii/scrubbing/server-side-scrubbing/>), plus what a
//! game needs: the player's OS user name sits in every path under their home directory
//! (`C:\Users\<name>\AppData\LocalLow\...` in Player.log, stack frames and module paths), and
//! machine names are often people's names. Project settings `scrubbing` turn parts off:
//! `{"ip": true, "user_paths": true, "device_name": true, "sensitive_keys": true,
//!   "credit_cards": true, "attachments": true, "extra_keys": ["steam_ticket"]}`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

pub const FILTERED: &str = "[Filtered]";

#[derive(Debug, Clone)]
pub struct ScrubConfig {
    pub ip: bool,
    pub user_paths: bool,
    pub device_name: bool,
    pub sensitive_keys: bool,
    pub credit_cards: bool,
    pub attachments: bool,
    pub extra_keys: Vec<String>,
}

impl Default for ScrubConfig {
    fn default() -> Self {
        ScrubConfig {
            ip: true,
            user_paths: true,
            device_name: true,
            sensitive_keys: true,
            credit_cards: true,
            attachments: true,
            extra_keys: Vec::new(),
        }
    }
}

impl ScrubConfig {
    pub fn from_project_settings(settings: &Value) -> Self {
        let mut c = ScrubConfig::default();
        let Some(s) = settings.get("scrubbing") else { return c };
        let b = |k: &str, d: bool| s.get(k).and_then(Value::as_bool).unwrap_or(d);
        c.ip = b("ip", c.ip);
        c.user_paths = b("user_paths", c.user_paths);
        c.device_name = b("device_name", c.device_name);
        c.sensitive_keys = b("sensitive_keys", c.sensitive_keys);
        c.credit_cards = b("credit_cards", c.credit_cards);
        c.attachments = b("attachments", c.attachments);
        c.extra_keys = s
            .get("extra_keys")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_lowercase)).collect())
            .unwrap_or_default();
        c
    }
}

/// Sentry's default sensitive field names (`sentry/relay` `relay-pii` "@password" rule and the
/// legacy `DEFAULT_SCRUBBED_FIELDS`), matched as substrings of the lowercased key.
const SENSITIVE: &[&str] = &[
    "password", "passwd", "secret", "api_key", "apikey", "access_token", "auth", "credentials", "mysql_pwd",
    "privatekey", "private_key", "token", "session_key", "sessionid", "csrf", "xsrf", "cookie",
];

/// Windows, macOS and Linux home directories: the segment after them is the user name.
static USER_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?P<pre>(?:[a-z]:)?[\\/]+(?:users|documents and settings)[\\/]+|/home/|/Users/)(?P<name>[^\\/\s:*?<>|]+)").unwrap()
});
static IPV4: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\b").unwrap());
/// IPv4 addresses in free text, except dotted versions: `Version=1.0.0.0` in .NET assembly names
/// and "version 2.0.1.7".
fn replace_ips(s: &str) -> std::borrow::Cow<'_, str> {
    IPV4.replace_all(s, |c: &regex::Captures| {
        let m = c.get(0).unwrap();
        let before = s[..m.start()].to_ascii_lowercase();
        let before = before.trim_end_matches([' ', '=', ':', 'v']);
        if before.ends_with("version") { m.as_str().to_string() } else { "[ip]".to_string() }
    })
}

static CARD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:\d[ -]?){12,18}\d\b").unwrap());

/// Home directory names that are not people.
const NOT_A_USER: &[&str] = &["public", "default", "default user", "all users", "shared", "[user]"];

pub fn scrub_user_paths(s: &str) -> std::borrow::Cow<'_, str> {
    USER_PATH.replace_all(s, |c: &regex::Captures| {
        let name = &c["name"];
        if NOT_A_USER.contains(&name.to_lowercase().as_str()) {
            c[0].to_string()
        } else {
            format!("{}[user]", &c["pre"])
        }
    })
}

fn luhn(digits: &str) -> bool {
    let d: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&d.len()) {
        return false;
    }
    let sum: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &x)| if i % 2 == 1 { let y = x * 2; if y > 9 { y - 9 } else { y } } else { x })
        .sum();
    sum % 10 == 0
}

fn scrub_string(s: &str, cfg: &ScrubConfig) -> Option<String> {
    let mut out = std::borrow::Cow::Borrowed(s);
    if cfg.user_paths {
        if let std::borrow::Cow::Owned(o) = scrub_user_paths(&out) {
            out = std::borrow::Cow::Owned(o);
        }
    }
    if cfg.credit_cards && CARD.is_match(&out) {
        let replaced = CARD.replace_all(&out, |c: &regex::Captures| if luhn(&c[0]) { FILTERED.to_string() } else { c[0].to_string() });
        if let std::borrow::Cow::Owned(o) = replaced {
            out = std::borrow::Cow::Owned(o);
        }
    }
    match out {
        std::borrow::Cow::Owned(o) => Some(o),
        std::borrow::Cow::Borrowed(_) => None,
    }
}

fn is_sensitive_key(key: &str, cfg: &ScrubConfig) -> bool {
    let k = key.to_lowercase();
    (cfg.sensitive_keys && SENSITIVE.iter().any(|s| k.contains(s))) || cfg.extra_keys.iter().any(|e| k == *e)
}

/// Walks a value: sensitive keys get `[Filtered]`, strings get path and card scrubbing.
fn walk(v: &mut Value, cfg: &ScrubConfig, depth: usize) {
    if depth > 64 {
        return;
    }
    match v {
        Value::String(s) => {
            if let Some(n) = scrub_string(s, cfg) {
                *s = n;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| walk(x, cfg, depth + 1)),
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if is_sensitive_key(k, cfg) && !x.is_null() && !(x.is_object() || x.is_array()) {
                    *x = Value::String(FILTERED.into());
                } else {
                    walk(x, cfg, depth + 1);
                }
            }
        }
        _ => {}
    }
}

/// Scrubs an event in place. Structural fields the pipeline relies on (ids, debug ids,
/// addresses, function names) are not touched by any rule.
pub fn scrub_event(event: &mut Value, cfg: &ScrubConfig) {
    if cfg.ip {
        if let Some(u) = event.get_mut("user").and_then(Value::as_object_mut) {
            u.remove("ip_address");
            if let Some(geo) = u.get_mut("geo") {
                *geo = Value::Null;
            }
        }
        if let Some(env) = event.pointer_mut("/request/env").and_then(Value::as_object_mut) {
            env.remove("REMOTE_ADDR");
        }
    }
    if cfg.device_name {
        if let Some(d) = event.pointer_mut("/contexts/device").and_then(Value::as_object_mut) {
            d.remove("name");
        }
        if let Some(o) = event.as_object_mut() {
            o.remove("server_name");
        }
    }
    // Keys whose content must stay intact for processing and display.
    let keep = ["event_id", "debug_meta", "fingerprint", "sdk", "modules"];
    if let Some(o) = event.as_object_mut() {
        for (k, v) in o.iter_mut() {
            if keep.contains(&k.as_str()) {
                continue;
            }
            walk(v, cfg, 0);
        }
        // Module paths: only user directories, nothing else.
        if cfg.user_paths
            && let Some(images) = o.get_mut("debug_meta").and_then(|d| d.get_mut("images")).and_then(Value::as_array_mut)
        {
            for img in images {
                for k in ["code_file", "debug_file"] {
                    if let Some(Value::String(s)) = img.get_mut(k)
                        && let std::borrow::Cow::Owned(n) = scrub_user_paths(s)
                    {
                        *s = n;
                    }
                }
            }
        }
    }
    if cfg.ip {
        // IPs inside free text (log messages, breadcrumbs).
        scrub_ips(event, 0, false);
    }
}

/// `bare`: also a string that is nothing but an address (inside frame vars, where no version
/// string is expected).
fn scrub_ips(v: &mut Value, depth: usize, bare: bool) {
    if depth > 64 {
        return;
    }
    match v {
        Value::String(s) if IPV4.is_match(s) => {
            // Version strings like 1.2.3.4 look like IPs; only scrub in prose-like strings.
            if bare || s.contains(' ') || s.contains('/') || s.contains(':') {
                *s = replace_ips(s).into_owned();
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| scrub_ips(x, depth + 1, bare)),
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                match k.as_str() {
                    "debug_meta" | "release" | "sdk" | "modules" | "version" | "build" => {}
                    // Stack frames: only `vars` is personal data in Relay's schema; package,
                    // function, module and paths are code (relay-event-schema
                    // src/protocol/stacktrace.rs, no `pii` attribute on them).
                    "frames" => {
                        for f in x.as_array_mut().into_iter().flatten() {
                            if let Some(vars) = f.get_mut("vars") {
                                scrub_ips(vars, depth + 2, true);
                            }
                        }
                    }
                    _ => scrub_ips(x, depth + 1, bare),
                }
            }
        }
        _ => {}
    }
}

/// Text attachments (Player.log…) get user paths and IPs scrubbed; binaries are left alone.
pub fn scrub_text_attachment(name: &str, content_type: Option<&str>, data: &[u8], cfg: &ScrubConfig) -> Option<Vec<u8>> {
    if !cfg.attachments {
        return None;
    }
    let lower = name.to_lowercase();
    let texty = content_type.is_some_and(|c| c.starts_with("text/") || c.contains("json"))
        || [".log", ".txt", ".json", ".xml", ".ini", ".cfg"].iter().any(|e| lower.ends_with(e));
    if !texty {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?;
    let mut out = if cfg.user_paths { scrub_user_paths(text).into_owned() } else { text.to_string() };
    if cfg.ip {
        out = replace_ips(&out).into_owned();
    }
    (out != text).then(|| out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn user_paths() {
        assert_eq!(scrub_user_paths(r"C:\Users\Ahmet\AppData\LocalLow\Studio\Game\Player.log"), r"C:\Users\[user]\AppData\LocalLow\Studio\Game\Player.log");
        assert_eq!(scrub_user_paths("/Users/berkay/Library/Logs/x"), "/Users/[user]/Library/Logs/x");
        assert_eq!(scrub_user_paths("/home/ali/.config/unity3d"), "/home/[user]/.config/unity3d");
        assert_eq!(scrub_user_paths("C:/Users/Public/Documents"), "C:/Users/Public/Documents");
        assert_eq!(scrub_user_paths("Z:\\work\\win\\CrashLab.exe"), "Z:\\work\\win\\CrashLab.exe");
        assert_eq!(scrub_user_paths(r"C:\Documents and Settings\Veli\x"), r"C:\Documents and Settings\[user]\x");
    }

    #[test]
    fn event_scrubbing() {
        let mut ev = json!({
            "event_id": "e", "user": {"id": "abc", "ip_address": "85.10.1.2"},
            "contexts": {"device": {"name": "Ahmet's PC", "model": "x"}},
            "extra": {"Password": "hunter2", "steam_ticket": "t", "note": "card 4111 1111 1111 1111 used"},
            "breadcrumbs": {"values": [{"message": "loaded C:\\Users\\Ahmet\\save.json from 10.0.0.5:7777"}]},
            "exception": {"values": [{"stacktrace": {"frames": [{"abs_path": "/Users/ahmet/proj/Assets/A.cs", "function": "Update"}]}}]},
            "debug_meta": {"images": [{"code_file": "C:\\Users\\Ahmet\\Desktop\\Game\\UnityPlayer.dll", "debug_id": "x"}]},
            "release": "game@1.2.3.4"
        });
        let mut cfg = ScrubConfig::default();
        cfg.extra_keys = vec!["steam_ticket".into()];
        scrub_event(&mut ev, &cfg);
        assert!(ev["user"].get("ip_address").is_none());
        assert_eq!(ev["user"]["id"], "abc");
        assert!(ev["contexts"]["device"].get("name").is_none());
        assert_eq!(ev["extra"]["Password"], FILTERED);
        assert_eq!(ev["extra"]["steam_ticket"], FILTERED);
        assert_eq!(ev["extra"]["note"], "card [Filtered] used");
        assert_eq!(ev["breadcrumbs"]["values"][0]["message"], "loaded C:\\Users\\[user]\\save.json from [ip]:7777");
        assert_eq!(ev["exception"]["values"][0]["stacktrace"]["frames"][0]["abs_path"], "/Users/[user]/proj/Assets/A.cs");
        assert_eq!(ev["exception"]["values"][0]["stacktrace"]["frames"][0]["function"], "Update");
        assert_eq!(ev["debug_meta"]["images"][0]["code_file"], "C:\\Users\\[user]\\Desktop\\Game\\UnityPlayer.dll");
        assert_eq!(ev["release"], "game@1.2.3.4");
    }

    /// SEF-270: a Mono frame's package is "Assembly-CSharp, Version=0.0.0.0, Culture=neutral,
    /// PublicKeyToken=null" and must stay as it is; real IPs in the same event still go.
    #[test]
    fn assembly_versions_are_not_ips() {
        let package = "Assembly-CSharp, Version=0.0.0.0, Culture=neutral, PublicKeyToken=null";
        let mut ev = json!({
            "exception": {"values": [{
                "type": "System.IO.FileNotFoundException",
                "value": "Could not load file or assembly 'Dissonance, Version=1.2.3.4, Culture=neutral' from 10.0.0.5",
                "stacktrace": {"frames": [{"package": package, "function": "Inventory.NullRef", "module": "Inventory", "vars": {"host": "192.168.1.20"}}]},
            }]},
            "threads": {"values": [{"stacktrace": {"frames": [{"package": "UnityEngine.CoreModule, Version=0.0.0.0, Culture=neutral"}]}}]},
            "logentry": {"formatted": "client 85.10.1.2 on version 2.0.1.7"},
        });
        scrub_event(&mut ev, &ScrubConfig::default());
        let x = &ev["exception"]["values"][0];
        assert_eq!(x["stacktrace"]["frames"][0]["package"], package);
        assert_eq!(x["stacktrace"]["frames"][0]["vars"]["host"], "[ip]", "frame vars are PII in Relay");
        assert_eq!(x["value"], "Could not load file or assembly 'Dissonance, Version=1.2.3.4, Culture=neutral' from [ip]");
        assert_eq!(ev["threads"]["values"][0]["stacktrace"]["frames"][0]["package"], "UnityEngine.CoreModule, Version=0.0.0.0, Culture=neutral");
        assert_eq!(ev["logentry"]["formatted"], "client [ip] on version 2.0.1.7");
        // Player.log lines the same way.
        let log = b"Loading Assembly-CSharp, Version=0.0.0.0, Culture=neutral\nconnect 10.1.2.3:7777\n";
        let out = scrub_text_attachment("Player.log", Some("text/plain"), log, &ScrubConfig::default()).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "Loading Assembly-CSharp, Version=0.0.0.0, Culture=neutral\nconnect [ip]:7777\n");
    }

    #[test]
    fn settings_turn_parts_off() {
        let cfg = ScrubConfig::from_project_settings(&json!({"scrubbing": {"ip": false, "device_name": false}}));
        let mut ev = json!({"user": {"ip_address": "1.2.3.4"}, "contexts": {"device": {"name": "PC"}}});
        scrub_event(&mut ev, &cfg);
        assert_eq!(ev["user"]["ip_address"], "1.2.3.4");
        assert_eq!(ev["contexts"]["device"]["name"], "PC");
    }

    #[test]
    fn attachments() {
        let cfg = ScrubConfig::default();
        let log = b"Mono path[0] = 'C:/Users/Ahmet/Desktop/Game/Game_Data/Managed'\nconnecting to 192.168.1.4\n";
        let out = scrub_text_attachment("Player.log", Some("text/plain"), log, &cfg).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "Mono path[0] = 'C:/Users/[user]/Desktop/Game/Game_Data/Managed'\nconnecting to [ip]\n");
        assert!(scrub_text_attachment("minidump.dmp", None, b"MDMP C:/Users/Ahmet", &cfg).is_none());
    }

    #[test]
    fn luhn_only() {
        assert!(luhn("4111111111111111"));
        assert!(!luhn("4111111111111112"));
    }
}
