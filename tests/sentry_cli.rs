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
        flightbox::api::tokens::create_org_token(&c, "studio", &url, "build").unwrap()
    };
    t.org_token = token.clone();

    let info = run(&cli, &token, &["info"]);
    assert!(info.contains("project:releases"), "{info}");

    // Debug files: the Portable PDB of the test player.
    let dir = std::env::temp_dir().join(format!("flightbox-cli-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(format!("{}/crashlab-mac/Assembly-CSharp.pdb", common::FIXTURES), dir.join("Assembly-CSharp.pdb")).unwrap();
    std::fs::copy(format!("{}/crashlab-mac/Assembly-CSharp.dll", common::FIXTURES), dir.join("Assembly-CSharp.dll")).unwrap();
    let up = run(&cli, &token, &["debug-files", "upload", "--org", "studio", "--project", "my-game", "--wait", dir.to_str().unwrap()]);
    assert!(up.contains("OK"), "{up}");
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM difs WHERE file_format = 'portablepdb'"), 1);
    // Uploading again finds everything already there.
    let again = run(&cli, &token, &["debug-files", "upload", "--org", "studio", "--project", "my-game", "--wait", dir.to_str().unwrap()]);
    assert!(again.contains("Nothing to upload") || again.contains("OK"), "{again}");
    std::fs::remove_dir_all(&dir).unwrap();

    // Releases as the game's PlayerBuilder.SentryReleaseCommands runs them.
    let release = "My Game@1.2.3+build.7";
    run(&cli, &token, &["releases", "new", release, "--org", "studio", "--project", "my-game"]);
    run(&cli, &token, &["releases", "set-commits", release, "--auto", "--org", "studio"]);
    // Without a repository integration sentry-cli reads the local git history and sends each
    // commit's changed files, which suspect commits need.
    assert!(t.query_i64("SELECT COUNT(*) FROM release_commit_files") > 0, "set-commits --auto sent no changed files");
    run(&cli, &token, &["releases", "finalize", release, "--org", "studio", "--project", "my-game"]);
    run(&cli, &token, &["deploys", "new", "--release", release, "-e", "playtest", "--org", "studio"]);
    let list = run(&cli, &token, &["releases", "list", "--org", "studio", "--project", "my-game"]);
    assert!(list.contains(release), "{list}");

    assert_eq!(t.query_i64("SELECT COUNT(*) FROM releases WHERE version = 'My Game@1.2.3+build.7' AND date_released IS NOT NULL"), 1);
    assert!(t.query_i64("SELECT COUNT(*) FROM release_commits") >= 1, "set-commits --auto sent the local git history");
    assert_eq!(t.query_i64("SELECT COUNT(*) FROM deploys WHERE environment = 'playtest'"), 1);
}

/// IL2CPP: C++ in the shape IL2CPP generates (`//<source_info:File.cs:line>` above each statement),
/// compiled with debug info; `sentry-cli debug-files upload --il2cpp-mapping` turns it into a
/// C++-to-C# line mapping that Symbolicator reads next to the object. Needs clang and dsymutil
/// (macOS); skipped without them.
#[tokio::test(flavor = "multi_thread")]
async fn il2cpp_line_mapping_is_stored_where_symbolicator_reads_it() {
    let Some(cli) = sentry_cli() else {
        eprintln!("SENTRY_CLI not set: skipping");
        return;
    };
    if Command::new("dsymutil").arg("--version").output().is_err() {
        eprintln!("no dsymutil: skipping");
        return;
    }
    let mut t = TestApp::with_config(|c| c.public_url = None);
    let url = serve(&t).await;
    let token = {
        let c = t.app.db.lock();
        flightbox::api::tokens::create_org_token(&c, "studio", &url, "build").unwrap()
    };
    t.org_token = token.clone();
    let dir = std::env::temp_dir().join(format!("flightbox-il2cpp-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let cpp = "#include <cstdio>\n\nextern \"C\" int Inventory_CountItems_m1(int* items, int n)\n{\n\tint v = 0;\n\t{\n\t\t//<source_info:/game/Assets/Scripts/Inventory.cs:37>\n\t\tv = items[n];\n\t\t//<source_info:/game/Assets/Scripts/Inventory.cs:38>\n\t\treturn v;\n\t}\n}\n\nint main() { int a[2] = {1, 2}; std::printf(\"%d\", Inventory_CountItems_m1(a, 1)); return 0; }\n";
    std::fs::write(dir.join("Bulk_Assembly-CSharp_0.cpp"), cpp).unwrap();
    let sh = |cmd: &str, args: &[&str]| {
        let out = Command::new(cmd).args(args).current_dir(&dir).output().unwrap();
        assert!(out.status.success(), "{cmd} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    sh("clang++", &["-g", "-O0", "-c", "Bulk_Assembly-CSharp_0.cpp", "-o", "bulk.o"]);
    sh("clang++", &["bulk.o", "-o", "GameAssembly"]);
    sh("dsymutil", &["GameAssembly"]);
    let dsym = dir.join("GameAssembly.dSYM");
    let up = run(&cli, &token, &["debug-files", "upload", "--org", "studio", "--project", "my-game", "--il2cpp-mapping", "--wait", dsym.to_str().unwrap()]);
    assert!(up.contains("Resolved il2cpp mappings for 1"), "{up}");
    assert!(!up.contains("error"), "{up}");
    // Next to the Mach-O's debug info, under its UUID (Symbolicator's unified layout).
    let (debug_path, il2cpp_path): (String, String) = {
        let c = t.app.db.lock();
        (
            c.query_row("SELECT path FROM difs WHERE file_format = 'macho' AND kind = 'dbg'", [], |r| r.get(0)).unwrap(),
            c.query_row("SELECT path FROM difs WHERE file_format = 'il2cpp'", [], |r| r.get(0)).unwrap(),
        )
    };
    assert_eq!(il2cpp_path, debug_path.replace("debuginfo", "il2cpp"));
    let mapping: serde_json::Value = serde_json::from_slice(&std::fs::read(t.app.processor.store.root().join(&il2cpp_path)).unwrap()).unwrap();
    let file = mapping.as_object().unwrap().iter().find(|(k, _)| k.ends_with("Bulk_Assembly-CSharp_0.cpp")).unwrap().1;
    assert_eq!(file["/game/Assets/Scripts/Inventory.cs"]["8"], 37, "C++ line 8 is C# line 37: {mapping}");
    let _ = std::fs::remove_dir_all(&dir);
}
