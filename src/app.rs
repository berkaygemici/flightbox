//! Configuration and the shared application state.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;

use crate::capture::Capture;
use crate::db::Db;
use crate::difs::DifStore;
use crate::grouping::Grouper;
use crate::process::Processor;
use crate::process::managed::PpdbCache;
use crate::process::native::SymbolicatorConfig;
use crate::ratelimit::RateLimiter;

#[derive(Clone, Debug)]
pub struct Config {
    pub listen: String,
    pub data_dir: PathBuf,
    pub capture_dir: Option<PathBuf>,
    pub symbolicator: Option<SymbolicatorConfig>,
    /// Public base URL (`https://crash.example.com`), used for DSNs and the chunk upload URL.
    pub public_url: Option<String>,
    pub max_envelope_bytes: usize,
    pub max_event_bytes: usize,
    /// Outgoing mail for email alerts: `FLIGHTBOX_SMTP_URL` (`smtps://user:pass@host:465`,
    /// `smtp://user:pass@host:587?tls=required`, or `smtp://host:25` on a trusted network) and
    /// `FLIGHTBOX_SMTP_FROM` (`flightbox <alerts@example.com>`).
    pub smtp: Option<SmtpConfig>,
}

#[derive(Clone, Debug)]
pub struct SmtpConfig {
    pub url: String,
    pub from: String,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Config {
    /// Reads `FLIGHTBOX_*` environment variables.
    pub fn from_env() -> Self {
        let data_dir = PathBuf::from(env("FLIGHTBOX_DATA").unwrap_or_else(|| "./data".into()));
        let symbolicator = env("FLIGHTBOX_SYMBOLICATOR_URL").map(|url| SymbolicatorConfig {
            url,
            store_path: env("FLIGHTBOX_SYMBOLICATOR_STORE_PATH")
                .unwrap_or_else(|| data_dir.join("difs").to_string_lossy().to_string()),
            public_sources: env("FLIGHTBOX_PUBLIC_SYMBOL_SOURCES").is_none_or(|v| v != "0" && v != "false"),
            timeout: Duration::from_secs(
                env("FLIGHTBOX_SYMBOLICATOR_TIMEOUT").and_then(|v| v.parse().ok()).unwrap_or(120),
            ),
        });
        Config {
            listen: env("FLIGHTBOX_LISTEN").unwrap_or_else(|| "0.0.0.0:8899".into()),
            capture_dir: env("FLIGHTBOX_CAPTURE_DIR").map(PathBuf::from),
            symbolicator,
            public_url: env("FLIGHTBOX_URL").map(|u| u.trim_end_matches('/').to_string()),
            // Relay allows 200 MB envelopes and 1 MB events (`relay-config/src/config.rs`). A
            // decompressed upload is held in memory, so on a small box the default is 100 MB
            // (the largest Unity minidump seen so far was 63 MB); FLIGHTBOX_MAX_ENVELOPE_MB
            // raises it.
            max_envelope_bytes: env("FLIGHTBOX_MAX_ENVELOPE_MB").and_then(|v| v.parse().ok()).unwrap_or(100) * 1024 * 1024,
            max_event_bytes: 1024 * 1024,
            smtp: env("FLIGHTBOX_SMTP_URL").map(|url| SmtpConfig {
                url,
                from: env("FLIGHTBOX_SMTP_FROM").unwrap_or_else(|| "flightbox <flightbox@localhost>".into()),
            }),
            data_dir,
        }
    }

    pub fn for_tests(data_dir: PathBuf) -> Self {
        Config {
            listen: "127.0.0.1:0".into(),
            data_dir,
            capture_dir: None,
            symbolicator: None,
            public_url: None,
            max_envelope_bytes: 200 * 1024 * 1024,
            max_event_bytes: 1024 * 1024,
            smtp: None,
        }
    }
}

pub struct App {
    pub config: Config,
    pub db: Db,
    pub processor: Arc<Processor>,
    pub capture: Option<Capture>,
    /// Wakes the worker when a job is queued.
    pub jobs: Arc<Notify>,
    pub limiter: RateLimiter,
    /// While no account exists: the one-time token that lets the first visitor create it
    /// (printed to the log by `serve`). Cleared once setup is done.
    pub setup_token: std::sync::Mutex<Option<String>>,
}

impl App {
    pub fn open(config: Config) -> anyhow::Result<Arc<App>> {
        std::fs::create_dir_all(&config.data_dir)?;
        std::fs::create_dir_all(config.data_dir.join("spool"))?;
        let db = Db::open(&config.data_dir.join("flightbox.db"))?;
        let store = DifStore::new(config.data_dir.join("difs"))?;
        let processor = Arc::new(Processor {
            db: db.clone(),
            store,
            data_dir: config.data_dir.clone(),
            grouper: Grouper::new(),
            ppdb: PpdbCache::new(16),
            symbolicator: config.symbolicator.clone(),
            http: reqwest::Client::builder().user_agent("flightbox").build()?,
        });
        let capture = match &config.capture_dir {
            Some(d) => Some(Capture::new(d)?),
            None => None,
        };
        let users: i64 = db.lock().query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        let setup_token = (users == 0).then(|| hex::encode(rand::random::<[u8; 16]>()));
        Ok(Arc::new(App {
            config,
            db,
            processor,
            capture,
            jobs: Arc::new(Notify::new()),
            limiter: RateLimiter::default(),
            setup_token: std::sync::Mutex::new(setup_token),
        }))
    }

    pub fn spool_dir(&self) -> PathBuf {
        self.config.data_dir.join("spool")
    }
}
