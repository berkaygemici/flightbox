//! Server-side fingerprint rules, Sentry's syntax and semantics
//! (src/sentry/grouping/fingerprinting/{parser,matchers,rules,utils}.py):
//!
//! ```text
//! # comments
//! error.type:System.Net.Sockets.SocketException -> network-error
//! stack.function:"Inventory.*" error.value:"*owner*" -> inventory, {{ default }} title="Inventory: {{ error.value }}"
//! tags.scene:Lobby !app:yes -> lobby-engine
//! ```
//!
//! Matchers of one kind (frames, exceptions, ...) must all hold for the same frame / exception;
//! every kind must find one. The first matching rule wins and replaces the SDK's fingerprint.

use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct Rule {
    pub matchers: Vec<Matcher>,
    pub fingerprint: Vec<String>,
    pub title: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Matcher {
    key: String,
    pattern: String,
    negated: bool,
    re: Option<Regex>,
}

/// Sentry's matcher names (matchers.py MATCHERS) mapped to the field they read.
fn canonical(key: &str) -> Option<&'static str> {
    Some(match key {
        "error.type" | "type" => "type",
        "error.value" | "value" => "value",
        "stack.module" | "module" => "module",
        "stack.abs_path" | "path" => "path",
        "stack.package" | "package" => "package",
        "stack.function" | "function" => "function",
        "message" => "message",
        "logger" => "logger",
        "level" => "level",
        "family" => "family",
        "app" => "app",
        "sdk" => "sdk",
        "release" => "release",
        _ => return None,
    })
}

/// Sentry's glob (src/sentry/utils/glob.py): `*` any run (only within a path segment with
/// `doublestar`, where `**` crosses segments), `?` one character, `[...]` a class.
fn glob_regex(pat: &str, ignorecase: bool, doublestar: bool, path_normalize: bool) -> Regex {
    let pat = if path_normalize { pat.replace('\\', "/") } else { pat.to_string() };
    let chars: Vec<char> = pat.chars().collect();
    let mut re = String::from("^");
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' if doublestar && chars.get(i + 1) == Some(&'*') => {
                re.push_str(".*");
                i += 1;
            }
            '*' if doublestar => re.push_str("[^/]*"),
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            '[' => match chars[i + 1..].iter().position(|&x| x == ']') {
                Some(end) => {
                    let class: String = chars[i + 1..i + 1 + end].iter().collect();
                    let class = class.strip_prefix('!').map(|c| format!("^{c}")).unwrap_or(class);
                    re.push('[');
                    re.push_str(&class.replace('\\', "\\\\"));
                    re.push(']');
                    i += end + 1;
                }
                None => re.push_str("\\["),
            },
            _ => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    RegexBuilder::new(&re).case_insensitive(ignorecase).dot_matches_new_line(true).build().unwrap_or_else(|_| Regex::new("$^").unwrap())
}

impl Matcher {
    fn new(key: &str, pattern: String, negated: bool) -> Result<Matcher, String> {
        let key = if key.starts_with("tags.") { key.to_string() } else { canonical(key).ok_or_else(|| format!("Unknown matcher '{key}'"))?.to_string() };
        let re = match key.as_str() {
            "path" | "package" | "release" => Some(glob_regex(&pattern, true, true, true)),
            "level" | "value" | "message" => Some(glob_regex(&pattern, true, false, false)),
            "family" | "sdk" | "app" => None,
            _ => Some(glob_regex(&pattern, false, false, false)),
        };
        Ok(Matcher { key, pattern, negated, re })
    }

    fn kind(&self) -> &'static str {
        match self.key.as_str() {
            "message" => "toplevel",
            "logger" | "level" => "log_info",
            "type" | "value" => "exceptions",
            "sdk" => "sdk",
            "family" => "family",
            "release" => "release",
            k if k.starts_with("tags.") => "tags",
            _ => "frames",
        }
    }

    fn is(&self, v: Option<&str>) -> bool {
        v.is_some_and(|v| self.re.as_ref().is_some_and(|r| r.is_match(v)))
    }

    fn path_is(&self, v: Option<&str>) -> bool {
        let Some(v) = v else { return false };
        let v = v.replace('\\', "/");
        self.is(Some(&v)) || (!v.starts_with('/') && self.is(Some(&format!("/{v}"))))
    }

    fn matches(&self, values: &Value) -> bool {
        let s = |k: &str| values.get(k).and_then(Value::as_str);
        let hit = match self.key.as_str() {
            "path" => self.path_is(s("abs_path")) || self.path_is(s("filename")),
            "message" => self.is(s("message")) || self.is(s("value")),
            "package" | "release" => self.path_is(s(&self.key)),
            "family" | "sdk" => s(&self.key).is_some_and(|v| self.pattern.split(',').any(|f| f == "all" || f == v)),
            "app" => match values.get("app").and_then(Value::as_bool) {
                Some(app) => app == matches!(self.pattern.to_ascii_lowercase().as_str(), "1" | "yes" | "true" | "on"),
                None => false,
            },
            k => self.is(s(k)),
        };
        hit != self.negated
    }

    fn text(&self) -> String {
        format!("{}{}:\"{}\"", if self.negated { "!" } else { "" }, self.key, self.pattern)
    }
}

// ---- Parsing ------------------------------------------------------------------------------------

struct Scan<'a> {
    s: &'a [u8],
    i: usize,
    line: usize,
}

impl Scan<'_> {
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn starts(&self, p: &str) -> bool {
        self.s[self.i..].starts_with(p.as_bytes())
    }
    fn err(&self, msg: &str) -> String {
        format!("line {}: {msg}", self.line)
    }
    /// `"..."` with backslash escapes.
    fn quoted(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                b'\\' => {
                    if let Some(n) = self.peek() {
                        out.push(n);
                        self.i += 1;
                    }
                }
                b'"' => return String::from_utf8(out).map_err(|_| self.err("invalid UTF-8")),
                _ => out.push(c),
            }
        }
        Err(self.err("unterminated quote"))
    }
    fn take_while(&mut self, f: impl Fn(u8) -> bool) -> String {
        let start = self.i;
        while self.peek().is_some_and(&f) {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.i]).into_owned()
    }
}

fn is_key(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')
}

fn parse_line(line: &str, n: usize) -> Result<Rule, String> {
    let mut sc = Scan { s: line.as_bytes(), i: 0, line: n };
    let mut matchers = Vec::new();
    loop {
        sc.ws();
        if sc.starts("->") {
            sc.i += 2;
            break;
        }
        if sc.peek().is_none() {
            return Err(sc.err("expected `->` and a fingerprint"));
        }
        let negated = sc.peek() == Some(b'!');
        if negated {
            sc.i += 1;
        }
        let key = if sc.peek() == Some(b'"') { sc.quoted()? } else { sc.take_while(is_key) };
        if key.is_empty() || sc.peek() != Some(b':') {
            // Sentry's hint for the usual slip: a missing or dash-lookalike arrow.
            return Err(sc.err(&format!("expected `key:value` near `{}`", String::from_utf8_lossy(&sc.s[sc.i.min(sc.s.len())..]).chars().take(24).collect::<String>())));
        }
        sc.i += 1;
        let pattern = if sc.peek() == Some(b'"') { sc.quoted()? } else { sc.take_while(|c| !c.is_ascii_whitespace()) };
        matchers.push(Matcher::new(&key, pattern, negated).map_err(|e| sc.err(&e))?);
    }
    if matchers.is_empty() {
        return Err(sc.err("a rule needs at least one matcher"));
    }
    let mut fingerprint = Vec::new();
    let mut title = None;
    loop {
        sc.ws();
        match sc.peek() {
            None => break,
            Some(b',') => {
                sc.i += 1;
                continue;
            }
            Some(b'"') => fingerprint.push(sc.quoted()?),
            Some(b'{') if sc.starts("{{") => {
                let end = line[sc.i..].find("}}").ok_or_else(|| sc.err("unterminated {{"))?;
                let var = line[sc.i + 2..sc.i + end].trim().to_string();
                sc.i += end + 2;
                fingerprint.push(format!("{{{{ {var} }}}}"));
            }
            Some(_) => {
                let word = sc.take_while(|c| !c.is_ascii_whitespace() && c != b',' && c != b'{' && c != b'=');
                if sc.peek() == Some(b'=') {
                    sc.i += 1;
                    if sc.peek() != Some(b'"') {
                        return Err(sc.err("attribute values are quoted: title=\"…\""));
                    }
                    let v = sc.quoted()?;
                    if word != "title" {
                        return Err(sc.err(&format!("Unknown attribute '{word}'")));
                    }
                    title = Some(v);
                } else if word.is_empty() {
                    return Err(sc.err("unexpected character"));
                } else {
                    fingerprint.push(word);
                }
            }
        }
    }
    if fingerprint.is_empty() {
        return Err(sc.err("a rule needs a fingerprint after `->`"));
    }
    let text = format!(
        "{} -> {}{}",
        matchers.iter().map(Matcher::text).collect::<Vec<_>>().join(" "),
        fingerprint.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(", "),
        title.as_ref().map(|t| format!(" title=\"{t}\"")).unwrap_or_default()
    );
    Ok(Rule { matchers, fingerprint, title, text })
}

/// Parses a rules text; the error names the line.
pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    let mut rules = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        // Lookalikes of `->` (em/en dash) that pasted text brings, as Sentry warns.
        if !l.contains("->") && (l.contains("—>") || l.contains("–>") || l.contains('→')) {
            return Err(format!("line {}: use `->` (a hyphen and >)", n + 1));
        }
        rules.push(parse_line(l, n + 1)?);
    }
    if rules.len() > 200 {
        return Err("at most 200 rules".into());
    }
    Ok(rules)
}

// ---- Matching -----------------------------------------------------------------------------------

/// Every stack trace's frames: exceptions, threads and the top level (Sentry's find_stack_frames).
fn frames(event: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut push = |st: Option<&Value>| {
        for f in st.and_then(|s| s.get("frames")).and_then(Value::as_array).into_iter().flatten() {
            out.push(json!({
                "function": f.get("function").and_then(Value::as_str).unwrap_or("<unknown>"),
                "abs_path": f.get("abs_path").or_else(|| f.get("filename")),
                "filename": f.get("filename"),
                "module": f.get("module"),
                "package": f.get("package"),
                "app": f.get("in_app"),
            }));
        }
    };
    let excs = event.pointer("/exception/values").or_else(|| event.get("exception")).and_then(Value::as_array);
    for e in excs.into_iter().flatten() {
        push(e.get("stacktrace"));
    }
    for t in event.pointer("/threads/values").and_then(Value::as_array).into_iter().flatten() {
        push(t.get("stacktrace"));
    }
    push(event.get("stacktrace"));
    out
}

fn values(event: &Value, kind: &str) -> Vec<Value> {
    let get = |k: &str| event.get(k).and_then(Value::as_str);
    let message = event
        .pointer("/logentry/formatted")
        .or_else(|| event.pointer("/logentry/message"))
        .and_then(Value::as_str)
        .or_else(|| get("message"))
        .map(|m| json!({"message": m.trim()}));
    let exceptions = || -> Vec<Value> {
        event
            .pointer("/exception/values")
            .or_else(|| event.get("exception"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|e| json!({"type": e.get("type"), "value": e.get("value").and_then(Value::as_str).map(str::trim)}))
            .collect()
    };
    match kind {
        "toplevel" => message.into_iter().chain(exceptions()).collect(),
        "exceptions" => exceptions(),
        "log_info" => vec![json!({"logger": get("logger"), "level": get("level")})],
        "frames" => frames(event),
        "tags" => {
            let mut m = serde_json::Map::new();
            match event.get("tags") {
                Some(Value::Object(o)) => {
                    for (k, v) in o {
                        m.insert(format!("tags.{k}"), Value::from(v.as_str().map(str::trim)));
                    }
                }
                Some(Value::Array(a)) => {
                    for pair in a {
                        if let (Some(k), Some(v)) = (pair.get(0).and_then(Value::as_str), pair.get(1)) {
                            m.insert(format!("tags.{k}"), Value::from(v.as_str().map(str::trim)));
                        }
                    }
                }
                _ => {}
            }
            vec![Value::Object(m)]
        }
        "sdk" => vec![json!({"sdk": event.pointer("/sdk/name")})],
        "family" => {
            let fam = match get("platform").unwrap_or("") {
                "native" | "c" | "cocoa" | "objc" | "swift" => "native",
                "javascript" | "node" => "javascript",
                _ => "other",
            };
            vec![json!({"family": fam})]
        }
        "release" => vec![json!({"release": get("release").map(str::trim)})],
        _ => vec![],
    }
}

impl Rule {
    pub fn matches(&self, event: &Value) -> bool {
        let mut kinds: Vec<&str> = self.matchers.iter().map(Matcher::kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds.iter().all(|kind| {
            let ms: Vec<&Matcher> = self.matchers.iter().filter(|m| m.kind() == *kind).collect();
            values(event, kind).iter().any(|v| ms.iter().all(|m| m.matches(v)))
        })
    }
}

/// Sentry's apply_server_side_fingerprinting (src/sentry/grouping/api.py): the first matching
/// rule's fingerprint replaces the event's, and the event remembers which rule (and the SDK's own
/// fingerprint) in `_fingerprint_info`.
pub fn apply(rules: &[Rule], event: &mut Value) {
    let client = event.get("fingerprint").and_then(Value::as_array).cloned();
    let Some(rule) = rules.iter().find(|r| r.matches(event)) else { return };
    let mut info = json!({"matched_rule": {"text": rule.text, "fingerprint": rule.fingerprint, "attributes": {}}});
    if let Some(t) = &rule.title {
        info["matched_rule"]["attributes"]["title"] = json!(t);
    }
    if let Some(c) = client
        && !(c.len() == 1 && c[0].as_str().is_some_and(|s| super::is_default_var(s)))
    {
        info["client_fingerprint"] = Value::Array(c);
    }
    event["fingerprint"] = json!(rule.fingerprint);
    event["_fingerprint_info"] = info;
}

/// A title template with `{{ variables }}` filled in from the event (expand_title_template).
pub fn expand_title(template: &str, event: &Value) -> String {
    let re = Regex::new(r"\{\{\s*(\S+?)\s*\}\}").unwrap();
    re.replace_all(template, |c: &regex::Captures| super::resolve_fingerprint_var(&format!("{{{{ {} }}}}", &c[1]), event)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev() -> Value {
        json!({
            "platform": "csharp", "level": "error", "release": "game@1.2.0", "logger": "unity",
            "tags": [["scene", "Lobby"], ["unity.device.name", "x"]],
            "sdk": {"name": "sentry.dotnet.unity"},
            "fingerprint": ["{{ default }}"],
            "exception": {"values": [{
                "type": "System.Net.Sockets.SocketException",
                "value": "Connection reset by peer ",
                "stacktrace": {"frames": [
                    {"function": "Update", "module": "Game.Net.Lobby", "abs_path": "/game/Assets/Net/Lobby.cs", "package": "Assembly-CSharp", "in_app": true},
                    {"function": "Receive", "module": "System.Net.Sockets.Socket", "package": "System", "in_app": false},
                ]},
            }]},
        })
    }

    fn first(text: &str, e: &Value) -> Option<Vec<String>> {
        parse(text).unwrap().into_iter().find(|r| r.matches(e)).map(|r| r.fingerprint)
    }

    #[test]
    fn parses_sentry_syntax() {
        let rules = parse(
            "# network\nerror.type:System.Net.Sockets.SocketException -> network-error\n\
             stack.function:\"Inventory.*\" error.value:\"*owner*\" -> inventory, {{ default }} title=\"Inventory: {{ error.value }}\"\n",
        )
        .unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[1].fingerprint, ["inventory", "{{ default }}"]);
        assert_eq!(rules[1].title.as_deref(), Some("Inventory: {{ error.value }}"));
        assert_eq!(rules[0].text, "type:\"System.Net.Sockets.SocketException\" -> \"network-error\"");
        for bad in ["error.type:X", "-> x", "bogus:1 -> x", "type:X -> x color=\"red\"", "type:X — > x", "type:\"X -> x"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse("type:X —> x").unwrap_err().contains("->"));
    }

    #[test]
    fn matches_like_sentry() {
        let e = ev();
        assert_eq!(first("error.type:System.Net.Sockets.SocketException -> net", &e), Some(vec!["net".into()]));
        assert_eq!(first("error.type:system.net.* -> net", &e), None, "types are case sensitive");
        assert_eq!(first("error.value:\"connection RESET*\" -> net", &e), Some(vec!["net".into()]), "values are not, and trimmed");
        assert_eq!(first("message:\"*reset by peer\" -> m", &e), Some(vec!["m".into()]), "message also tests exception values");
        // Frame matchers of one rule must hold for the same frame.
        assert_eq!(first("stack.function:Update stack.module:System.* -> x", &e), None);
        assert_eq!(first("stack.function:Receive stack.module:System.* -> x", &e), Some(vec!["x".into()]));
        assert_eq!(first("stack.abs_path:**/Net/*.cs app:yes -> x", &e), Some(vec!["x".into()]));
        assert_eq!(first("stack.abs_path:**/net/*.CS -> x", &e), Some(vec!["x".into()]), "paths ignore case");
        assert_eq!(first("stack.package:assembly-csharp -> x", &e), Some(vec!["x".into()]));
        assert_eq!(first("tags.scene:Lobby level:ERROR -> x", &e), Some(vec!["x".into()]));
        assert_eq!(first("!tags.scene:Lobby -> x", &e), None);
        assert_eq!(first("release:game@1.* family:other sdk:sentry.dotnet.unity -> x", &e), Some(vec!["x".into()]));
        assert_eq!(first("family:native -> x", &e), None);
        assert_eq!(first("logger:unity -> x", &e), Some(vec!["x".into()]));
    }

    #[test]
    fn apply_records_the_rule_and_client_fingerprint() {
        let mut e = ev();
        e["fingerprint"] = json!(["sdk-group"]);
        apply(&parse("error.type:System.Net.Sockets.SocketException -> network, {{ tags.scene }} title=\"Network: {{ error.value }}\"").unwrap(), &mut e);
        assert_eq!(e["fingerprint"], json!(["network", "{{ tags.scene }}"]));
        assert_eq!(e["_fingerprint_info"]["client_fingerprint"], json!(["sdk-group"]));
        assert_eq!(e["_fingerprint_info"]["matched_rule"]["attributes"]["title"], "Network: {{ error.value }}");
        assert_eq!(expand_title("Network: {{ error.value }}", &e), "Network: Connection reset by peer ");
        let mut untouched = ev();
        apply(&parse("error.type:Nope -> x").unwrap(), &mut untouched);
        assert!(untouched.get("_fingerprint_info").is_none());
    }
}
