use std::sync::Arc;

use flightbox::app::{App, Config};

const USAGE: &str = "flightbox — a small crash and error collector for Unity games

usage:
  flightbox [serve]                         run the server (configured with FLIGHTBOX_* env vars)
  flightbox init --org <slug> --project <slug> [--email <e> --password <p>]
                                            create an organization, project, DSN key and an
                                            admin user with an API token for sentry-cli
  flightbox token --email <e> [--name <n>]  create another API token for a user
  flightbox difs-import <store> <file>...   put local debug files into a debug file store
  flightbox mcp [--url <u>] [--token <t>]   MCP server over stdio for AI assistants, forwarding
                                            to a flightbox server (or FLIGHTBOX_URL and
                                            FLIGHTBOX_TOKEN); the server also serves it at /mcp

environment:
  FLIGHTBOX_LISTEN                 address to listen on (0.0.0.0:8899)
  FLIGHTBOX_DATA                   data directory (./data)
  FLIGHTBOX_URL                    public base URL, used in DSNs and upload URLs
  FLIGHTBOX_SYMBOLICATOR_URL       Symbolicator for native crashes (e.g. http://127.0.0.1:3021)
  FLIGHTBOX_SYMBOLICATOR_STORE_PATH  the debug file store as Symbolicator sees it
  FLIGHTBOX_PUBLIC_SYMBOL_SOURCES  query Microsoft's and Unity's symbol servers (1)
  FLIGHTBOX_CAPTURE_DIR            also write every ingest request to this directory
";

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    // stdout carries the MCP protocol in `mcp` mode: logs go to stderr.
    if args.get(1).map(String::as_str) == Some("mcp") {
        tracing_subscriber::fmt().with_writer(std::io::stderr).with_env_filter(tracing_subscriber::EnvFilter::new("warn")).init();
        let url = arg(&args, "--url").or_else(|| std::env::var("FLIGHTBOX_URL").ok()).ok_or_else(|| anyhow::anyhow!("pass --url or set FLIGHTBOX_URL"))?;
        let token = arg(&args, "--token").or_else(|| std::env::var("FLIGHTBOX_TOKEN").ok()).ok_or_else(|| anyhow::anyhow!("pass --token or set FLIGHTBOX_TOKEN"))?;
        return flightbox::mcp::stdio_bridge(&url, &token).await;
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,goblin=error,symbolic=warn".into()),
        )
        .init();

    match args.get(1).map(String::as_str) {
        None | Some("serve") => serve().await,
        Some("init") => init(&args[2..]),
        Some("token") => token(&args[2..]),
        Some("difs-import") => difs_import(&args[2..]),
        Some("-h" | "--help" | "help") => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => anyhow::bail!("unknown command {other:?}\n\n{USAGE}"),
    }
}

async fn serve() -> anyhow::Result<()> {
    let config = Config::from_env();
    let app = App::open(config)?;
    if let Some(c) = &app.capture {
        tracing::info!("capturing raw requests to {}", c.dir().display());
    }
    match &app.config.symbolicator {
        Some(s) => tracing::info!("native crashes: symbolicator at {}", s.url),
        None => tracing::warn!("FLIGHTBOX_SYMBOLICATOR_URL is not set: minidumps are stored but not symbolicated"),
    }
    if let Some(token) = app.setup_token.lock().unwrap().clone() {
        let base = app.config.public_url.clone().unwrap_or_else(|| format!("http://{}", app.config.listen.replace("0.0.0.0", "127.0.0.1")));
        tracing::warn!("no account yet: open {base}/setup?token={token} to create the first one (or run `flightbox init`)");
    }
    tokio::spawn(flightbox::worker::run(Arc::clone(&app)));
    let listener = tokio::net::TcpListener::bind(&app.config.listen).await?;
    tracing::info!("listening on {}", app.config.listen);
    axum::serve(
        listener,
        flightbox::server::router(app).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

fn init(args: &[String]) -> anyhow::Result<()> {
    let org = arg(args, "--org").ok_or_else(|| anyhow::anyhow!("--org is required"))?;
    let project = arg(args, "--project").ok_or_else(|| anyhow::anyhow!("--project is required"))?;
    let config = Config::from_env();
    std::fs::create_dir_all(&config.data_dir)?;
    let db = flightbox::db::Db::open(&config.data_dir.join("flightbox.db"))?;
    let out = flightbox::api::bootstrap::init(
        &db,
        &org,
        &project,
        arg(args, "--email").as_deref(),
        arg(args, "--password").as_deref(),
        config.public_url.as_deref(),
    )?;
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

fn token(args: &[String]) -> anyhow::Result<()> {
    let email = arg(args, "--email").ok_or_else(|| anyhow::anyhow!("--email is required"))?;
    let name = arg(args, "--name").unwrap_or_else(|| "cli".into());
    let config = Config::from_env();
    let db = flightbox::db::Db::open(&config.data_dir.join("flightbox.db"))?;
    let conn = db.lock();
    let user_id: i64 = conn.query_row("SELECT id FROM users WHERE email = ?", [&email], |r| r.get(0))?;
    let t = flightbox::api::tokens::create_token(&conn, Some(user_id), &name, flightbox::api::tokens::ALL_SCOPES)?;
    println!("{t}");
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
