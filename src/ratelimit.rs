//! Server-side rate limiting with the SDK protocol's answer: `429 Too Many Requests`,
//! `Retry-After` and `X-Sentry-Rate-Limits: <seconds>:<categories>:<scope>:<reason>`
//! (<https://develop.sentry.dev/sdk/expected-features/rate-limiting/>, Relay
//! `relay-quotas/src/rate_limit.rs`). The SDK then stops sending that category until the time is
//! up, so a crash loop on thousands of machines costs one rejected request each, not a flood.
//!
//! Two limits, both on error events (attachments travel with their event and share its fate):
//! * per DSN key: `rate_limit_count` events per `rate_limit_window` seconds, fixed window;
//! * per project, spike protection: events per minute above
//!   `max(floor, multiplier × average per minute over the last 24 hours)` are refused until the
//!   minute is over. Defaults: floor 600/min, multiplier 10; project settings
//!   `spike_protection: {floor, multiplier, enabled}` change them.

use std::collections::HashMap;
use std::sync::Mutex;

/// Event categories the limits apply to (`DataCategory` names).
pub const EVENT_CATEGORIES: &str = "error;default;attachment;attachment_item";

#[derive(Debug, Clone, PartialEq)]
pub struct Limited {
    pub retry_after: u64,
    pub scope: &'static str,
    pub reason: &'static str,
}

impl Limited {
    pub fn header(&self) -> String {
        format!("{}:{}:{}:{}", self.retry_after, EVENT_CATEGORIES, self.scope, self.reason)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SpikeSettings {
    pub enabled: bool,
    pub floor: u64,
    pub multiplier: f64,
}

impl Default for SpikeSettings {
    fn default() -> Self {
        SpikeSettings {
            enabled: true,
            floor: 600,
            multiplier: 10.0,
        }
    }
}

impl SpikeSettings {
    pub fn from_project_settings(settings: &serde_json::Value) -> Self {
        let mut s = SpikeSettings::default();
        if let Some(sp) = settings.get("spike_protection") {
            if let Some(e) = sp.get("enabled").and_then(serde_json::Value::as_bool) {
                s.enabled = e;
            }
            if let Some(f) = sp.get("floor").and_then(serde_json::Value::as_u64) {
                s.floor = f;
            }
            if let Some(m) = sp.get("multiplier").and_then(serde_json::Value::as_f64) {
                s.multiplier = m;
            }
        }
        s
    }
}

const MINUTES_PER_DAY: usize = 1440;
/// One slot more than a day, so the current minute never overwrites the oldest one still counted.
const SLOTS: usize = MINUTES_PER_DAY + 1;

struct ProjectWindow {
    /// Accepted events per minute, ring buffer over the last 24 hours.
    minutes: Vec<u32>,
    /// Absolute minute index of each slot, to know when a slot is stale.
    stamps: Vec<u64>,
}

impl ProjectWindow {
    fn new() -> Self {
        ProjectWindow {
            minutes: vec![0; SLOTS],
            stamps: vec![0; SLOTS],
        }
    }

    fn slot(&mut self, minute: u64) -> &mut u32 {
        let i = (minute % SLOTS as u64) as usize;
        if self.stamps[i] != minute {
            self.stamps[i] = minute;
            self.minutes[i] = 0;
        }
        &mut self.minutes[i]
    }

    /// Average events per minute over the 24 hours before `minute` (excluding it).
    fn baseline(&self, minute: u64) -> f64 {
        let mut sum = 0u64;
        for (i, stamp) in self.stamps.iter().enumerate() {
            if *stamp < minute && minute - *stamp <= MINUTES_PER_DAY as u64 {
                sum += self.minutes[i] as u64;
            }
        }
        sum as f64 / MINUTES_PER_DAY as f64
    }
}

#[derive(Default)]
pub struct RateLimiter {
    keys: Mutex<HashMap<i64, (u64, u64)>>, // key id → (window start, count)
    projects: Mutex<HashMap<i64, ProjectWindow>>,
}

impl RateLimiter {
    /// Checks and counts one event at `now_s`. Returns the limit that refused it, if any.
    pub fn check_event(
        &self,
        key_id: i64,
        key_limit: Option<(u64, u64)>,
        project_id: i64,
        spike: SpikeSettings,
        now_s: u64,
    ) -> Option<Limited> {
        if let Some((count, window)) = key_limit.filter(|(c, w)| *c > 0 && *w > 0) {
            let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
            let start = now_s / window * window;
            let entry = keys.entry(key_id).or_insert((start, 0));
            if entry.0 != start {
                *entry = (start, 0);
            }
            if entry.1 >= count {
                return Some(Limited {
                    retry_after: (start + window - now_s).max(1),
                    scope: "key",
                    reason: "key_quota",
                });
            }
            entry.1 += 1;
        }
        if spike.enabled {
            let minute = now_s / 60;
            let mut projects = self.projects.lock().unwrap_or_else(|e| e.into_inner());
            let w = projects.entry(project_id).or_insert_with(ProjectWindow::new);
            let limit = (spike.multiplier * w.baseline(minute)).max(spike.floor as f64) as u32;
            let slot = w.slot(minute);
            if *slot >= limit {
                return Some(Limited {
                    retry_after: (60 - now_s % 60).max(1),
                    scope: "project",
                    reason: "spike_protection",
                });
            }
            *slot += 1;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_quota_fixed_window() {
        let rl = RateLimiter::default();
        let off = SpikeSettings { enabled: false, ..Default::default() };
        for _ in 0..3 {
            assert!(rl.check_event(1, Some((3, 60)), 1, off, 120).is_none());
        }
        let l = rl.check_event(1, Some((3, 60)), 1, off, 130).unwrap();
        assert_eq!(l.retry_after, 50);
        assert_eq!(l.header(), "50:error;default;attachment;attachment_item:key:key_quota");
        // Next window opens.
        assert!(rl.check_event(1, Some((3, 60)), 1, off, 180).is_none());
        // Other keys are not affected.
        assert!(rl.check_event(2, Some((3, 60)), 1, off, 130).is_none());
    }

    #[test]
    fn spike_protection_floor_and_baseline() {
        let rl = RateLimiter::default();
        let s = SpikeSettings { enabled: true, floor: 5, multiplier: 10.0 };
        let t = 1_000_000 * 60;
        for _ in 0..5 {
            assert!(rl.check_event(1, None, 7, s, t).is_none());
        }
        let l = rl.check_event(1, None, 7, s, t + 10).unwrap();
        assert_eq!((l.scope, l.reason, l.retry_after), ("project", "spike_protection", 50));
        // A steady high volume raises the limit: 1440 minutes of 10/min → baseline 10 → 100/min.
        let rl = RateLimiter::default();
        for m in 0..MINUTES_PER_DAY as u64 {
            for _ in 0..10 {
                rl.check_event(1, None, 8, SpikeSettings { enabled: true, floor: 1000, multiplier: 10.0 }, t + m * 60);
            }
        }
        let now = t + MINUTES_PER_DAY as u64 * 60;
        let mut accepted = 0;
        while rl.check_event(1, None, 8, s, now).is_none() {
            accepted += 1;
        }
        assert_eq!(accepted, 100);
    }

    #[test]
    fn settings_from_project() {
        let s = SpikeSettings::from_project_settings(&serde_json::json!({"spike_protection": {"enabled": false, "floor": 50}}));
        assert!(!s.enabled);
        assert_eq!(s.floor, 50);
    }
}
