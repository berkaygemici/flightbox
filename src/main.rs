use std::sync::Arc;

use flightbox::capture::Capture;
use flightbox::server::{AppState, router};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("difs-import") {
        return difs_import(&args[2..]);
    }

    let listen = std::env::var("FLIGHTBOX_LISTEN").unwrap_or_else(|_| "0.0.0.0:8899".into());
    let capture = match std::env::var("FLIGHTBOX_CAPTURE_DIR") {
        Ok(dir) if !dir.is_empty() => Some(Capture::new(dir)?),
        _ => None,
    };
    if let Some(c) = &capture {
        tracing::info!("capturing raw requests to {}", c.dir().display());
    }
    let state = Arc::new(AppState {
        capture,
        max_body: 100 * 1024 * 1024,
    });

    let listener = tokio::net::TcpListener::bind(&listen).await?;
    tracing::info!("listening on {listen}");
    axum::serve(listener, router(state)).await?;
    Ok(())
}

/// `flightbox difs-import <store-dir> <file>...`: puts local debug files into the store.
fn difs_import(args: &[String]) -> anyhow::Result<()> {
    let (root, files) = args.split_first().ok_or_else(|| anyhow::anyhow!("usage: difs-import <store> <file>..."))?;
    let store = flightbox::difs::DifStore::new(root)?;
    for f in files {
        let data = std::fs::read(f)?;
        let name = std::path::Path::new(f).file_name().and_then(|n| n.to_str());
        match store.store(&data, name) {
            Ok(infos) => {
                for i in infos {
                    println!("{f}: {} {} {} {} [{}]", i.debug_id, i.arch, i.file_format, i.path, i.features.join(","));
                }
            }
            Err(e) => println!("{f}: skipped ({e})"),
        }
    }
    Ok(())
}
