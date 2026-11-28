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
