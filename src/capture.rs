//! Capture mode: writes every ingest request to disk exactly as it arrived (method, URI, headers,
//! raw body). Used to collect real SDK traffic as samples and test fixtures.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use axum::http::{HeaderMap, Method, Uri};
use serde_json::json;

pub struct Capture {
    dir: PathBuf,
    seq: AtomicU64,
}

impl Capture {
    pub fn new(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Capture {
            dir,
            seq: AtomicU64::new(0),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Writes `<stamp>-<seq>.json` (request line and headers) and `<stamp>-<seq>.body`.
    pub fn write(&self, method: &Method, uri: &Uri, headers: &HeaderMap, body: &[u8]) -> std::io::Result<PathBuf> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let now = time::OffsetDateTime::now_utc();
        let stamp = format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}-{:04}",
            now.year(),
            now.month() as u8,
            now.day(),
            now.hour(),
            now.minute(),
            now.second(),
            seq
        );
        let hdrs: Vec<_> = headers
            .iter()
            .map(|(k, v)| json!([k.as_str(), String::from_utf8_lossy(v.as_bytes())]))
            .collect();
        let meta = json!({
            "method": method.as_str(),
            "uri": uri.to_string(),
            "headers": hdrs,
            "body_len": body.len(),
        });
        let base = self.dir.join(stamp);
        std::fs::write(base.with_extension("json"), serde_json::to_vec_pretty(&meta)?)?;
        std::fs::write(base.with_extension("body"), body)?;
        Ok(base)
    }
}
