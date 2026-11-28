//! The real `sentry-cli` against a running flightbox: the commands a Unity game's build script
//! runs (`debug-files upload --wait`, `releases new / set-commits --auto / finalize`,
//! `deploys new`), with nothing but an organization token.
//!
//! Needs a sentry-cli binary: `SENTRY_CLI=/path/to/sentry-cli cargo test --test sentry_cli`
//! (the Sentry Unity package ships one under `Editor/sentry-cli/`). Skipped when unset.

mod common;

use std::process::Command;

use common::TestApp;

fn sentry_cli() -> Option<String> {
    std::env::var("SENTRY_CLI").ok().filter(|p| std::path::Path::new(p).exists())
}

async fn serve(t: &TestApp) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = flightbox::server::router(t.app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    tokio::spawn(flightbox::worker::run(t.app.clone()));
    format!("http://{addr}")
}

fn run(cli: &str, token: &str, args: &[&str]) -> String {
    let out = Command::new(cli)
        .args(args)
        .env("SENTRY_AUTH_TOKEN", token)
        .env_remove("SENTRY_URL")
        .env_remove("SENTRY_ORG")
        .env_remove("SENTRY_PROJECT")
        .env("SENTRY_LOAD_DOTENV", "0")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "sentry-cli {args:?} failed:\n{text}");
    text
}

#[tokio::test(flavor = "multi_thread")]
async fn game_build_commands_work_with_only_the_token_changed() {
    let Some(cli) = sentry_cli() else {
        eprintln!("SENTRY_CLI not set: skipping the sentry-cli test");
        return;
    };
    // The URL travels inside the organization token, so the server's public URL must be the
    // address it listens on.
    // No configured public URL: absolute URLs (the chunk upload URL) come from the Host header.
    let mut t = TestApp::with_config(|c| c.public_url = None);
    let url = serve(&t).await;
    let token = {
        let c = t.app.db.lock();
        flightbox::api::tokens::create_org_token(&c, "sefik-studios", &url, "build").unwrap()
    };
    t.org_token = token.clone();

    let info = run(&cli, &token, &["info"]);
    assert!(info.contains("project:releases"), "{info}");

    // Debug files: the Portable PDB of the test player.
    let dir = std::env::temp_dir().join(format!("flightbox-cli-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(format!("{}/crashlab-mac/Assembly-CSharp.pdb", common::FIXTURES), dir.join("Assembly-CSharp.pdb")).unwrap();
    std::fs::copy(format!("{}/crashlab-mac/Assembly-CSharp.dll", common::FIXTURES), dir.join("Assembly-CSharp.dll")).unwrap();
    let up = run(&cli, &token, &["debug-files", "upload", "--org", "sefik-studios", "--project", "dude-trust-me", "--wait", dir.to_str().unwrap()]);
    assert!(up.contains("OK"), "{up}");
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM difs WHERE file_format = 'portablepdb'"), 1);
    // Uploading again finds everything already there.
    let again = run(&cli, &token, &["debug-files", "upload", "--org", "sefik-studios", "--project", "dude-trust-me", "--wait", dir.to_str().unwrap()]);
    assert!(again.contains("Nothing to upload") || again.contains("OK"), "{again}");
    std::fs::remove_dir_all(&dir).unwrap();

    // Releases as the game's PlayerBuilder.SentryReleaseCommands runs them.
    let release = "Dude Trust Me@1.2.3+build.7";
    run(&cli, &token, &["releases", "new", release, "--org", "sefik-studios", "--project", "dude-trust-me"]);
    run(&cli, &token, &["releases", "set-commits", release, "--auto", "--org", "sefik-studios"]);
    run(&cli, &token, &["releases", "finalize", release, "--org", "sefik-studios", "--project", "dude-trust-me"]);
    run(&cli, &token, &["deploys", "new", "--release", release, "-e", "playtest", "--org", "sefik-studios"]);
    let list = run(&cli, &token, &["releases", "list", "--org", "sefik-studios", "--project", "dude-trust-me"]);
    assert!(list.contains(release), "{list}");

    assert_eq!(t.query_i64("SELECT COUNT(*) FROM releases WHERE version = 'Dude Trust Me@1.2.3+build.7' AND date_released IS NOT NULL"), 1);
    assert!(t.query_i64("SELECT COUNT(*) FROM release_commits") >= 1, "set-commits --auto sent the local git history");
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM deploys WHERE environment = 'playtest'"), 1);
}
