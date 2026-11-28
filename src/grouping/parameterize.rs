//! Replaces event-specific values in messages with placeholders, so `Player 1234 left` and
//! `Player 99 left` group together. A subset of Sentry's parameterization
//! (`src/sentry/grouping/parameterization.py`): the same placeholder names and order of
//! precedence, simplified patterns (Rust's regex has no look-around).

use std::sync::LazyLock;

use regex::Regex;

struct Rule {
    name: &'static str,
    re: Regex,
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let r = |name, pat: &str| Rule {
        name,
        re: Regex::new(pat).expect("valid parameterization regex"),
    };
    vec![
        r("email", r"[a-zA-Z0-9.!#$%&'*+/=?^_`{|}~-]{1,254}@[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)+"),
        r("url", r"\b(?:https?|ftp|file|wss?)://[^\s<>\x22']+"),
        r("uuid", r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"),
        r("sha1", r"\b[0-9a-fA-F]{40}\b"),
        r("md5", r"\b[0-9a-fA-F]{32}\b"),
        r(
            "date",
            r"\b\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?\b|\b\d{1,2}:\d{2}:\d{2}(?:\.\d+)?\b",
        ),
        r("duration", r"\b\d{1,20}ms\b|\b\d{1,20}(?:\.\d{1,20})?s\b"),
        r("mac_addr", r"\b(?:[0-9a-fA-F]{2}[:-]){5}[0-9a-fA-F]{2}\b"),
        r(
            "ip",
            r"\b(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\b|\b(?:[0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}\b",
        ),
        r("hex", r"\b0[xX][0-9a-fA-F]+\b|\b[0-9a-fA-F]*\d[0-9a-fA-F]*[a-fA-F][0-9a-fA-F]{6,}\b|\b[0-9a-fA-F]*[a-fA-F][0-9a-fA-F]*\d[0-9a-fA-F]{6,}\b"),
        r("float", r"[-+]?\b\d+\.\d+\b"),
        r("int", r"[-+]?\b\d+\b"),
        r("bool", r"\b(?i:true|false)\b"),
    ]
});

/// Returns `message` with event-specific values replaced by `<name>` placeholders.
pub fn parameterize(message: &str) -> String {
    let mut out = message.to_string();
    for rule in RULES.iter() {
        if rule.re.is_match(&out) {
            out = rule.re.replace_all(&out, format!("<{}>", rule.name)).into_owned();
        }
    }
    out
}

/// Sentry trims messages to their first two lines for grouping (`_trim_extra_lines`).
pub fn trim_lines(s: &str) -> String {
    let mut lines = s.trim().lines();
    match (lines.next(), lines.next()) {
        (Some(a), Some(b)) => format!("{a}\n{b}"),
        (Some(a), None) => a.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::parameterize;

    #[test]
    fn replaces_values() {
        assert_eq!(parameterize("Player 1234 left"), "Player <int> left");
        assert_eq!(parameterize("took 15ms"), "took <duration>");
        assert_eq!(parameterize("ratio 0.75 too high"), "ratio <float> too high");
        assert_eq!(parameterize("id 9ec79c33-ec99-42ab-8353-589fcb2e04dc"), "id <uuid>");
        assert_eq!(parameterize("ptr 0x7ffe1234"), "ptr <hex>");
        assert_eq!(parameterize("from 192.168.1.20 at 2026-11-28T02:09:10Z"), "from <ip> at <date>");
        assert_eq!(parameterize("mail a.b@example.com"), "mail <email>");
        assert_eq!(parameterize("get https://x.io/a?b=1 failed"), "get <url> failed");
        assert_eq!(parameterize("flag True"), "flag <bool>");
    }

    #[test]
    fn keeps_words_and_names() {
        assert_eq!(parameterize("Inventory owner is missing"), "Inventory owner is missing");
        assert_eq!(parameterize("Vector3 is NaN"), "Vector3 is NaN");
        assert_eq!(parameterize("Could not find a part of the path \"/nonexistent-crashlab/missing-save.json\"."),
                   "Could not find a part of the path \"/nonexistent-crashlab/missing-save.json\".");
    }
}
