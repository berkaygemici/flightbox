<p align="center"><img src="docs/logo.svg" width="96" alt="flightbox logo"></p>

<h1 align="center">flightbox</h1>
<h3 align="center">Self-hosted crash reporting for Unity games</h3>

<div align="center">

<img src="docs/screenshots/issues.jpg" width="100%" alt="The issue list: errors and crashes with trends, events and players">

<p align="center">
  <a href="https://github.com/berkaygemici/flightbox/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/berkaygemici/flightbox/ci.yml?branch=main&style=flat&logo=githubactions&logoColor=F8F8F8&label=CI&labelColor=212123" alt="CI"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Version-0.1.0-ff5b1f?style=flat&logo=semver&logoColor=F8F8F8&labelColor=212123" alt="Version 0.1.0"></a>
  <a href="#license"><img src="https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-ff5b1f?style=flat&logo=opensourceinitiative&logoColor=F8F8F8&labelColor=212123" alt="License: MIT or Apache-2.0"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-stable-ff5b1f?style=flat&logo=rust&logoColor=F8F8F8&labelColor=212123" alt="Rust"></a>
  <a href="https://github.com/getsentry/sentry-unity"><img src="https://img.shields.io/badge/Sentry%20Unity%20SDK-4.x-ff5b1f?style=flat&logo=unity&logoColor=F8F8F8&labelColor=212123" alt="Works with Sentry Unity SDK 4.x"></a>
  <a href="docs/mcp.md"><img src="https://img.shields.io/badge/MCP-server-ff5b1f?style=flat&logo=modelcontextprotocol&logoColor=F8F8F8&labelColor=212123" alt="MCP server"></a>
</p>

<p align="center">
  <a href="#quick-start"><b>Quick start</b></a> ·
  <a href="#highlights">Highlights</a> ·
  <a href="#a-look-around">Screenshots</a> ·
  <a href="#pointing-a-unity-game-at-it">Unity setup</a> ·
  <a href="docs/mcp.md">MCP</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

</div>

## About

flightbox is a small crash and error collector for Unity games that you run yourself. It accepts
the stock Sentry SDKs (Sentry Unity, `sentry-cli`) as they are, resolves native crashes
(minidumps) and Mono C# stack traces down to file and line, and runs as one Rust binary on a
single small machine. Point the game's DSN at it and nothing else in the game changes.

**Good for:** studios whose player count has outgrown a cloud quota, games that ship native
plugins and need to see real native crashes, and teams that want their crash data on their own
box.

**Also for machines:** an MCP server lets Claude Code, Cursor, VS Code and other AI assistants
search issues, read stack traces with file and line, and resolve issues.

Not affiliated with or endorsed by Sentry. It speaks Sentry's open SDK protocol.

## Why

Cloud Sentry's quota grows with the player count; when it runs out, events are dropped until the
period resets and crashes become invisible. Self-hosted Sentry needs 40+ containers and 16 GB of
RAM. Lighter Sentry-compatible servers do not process minidumps or Mono IL offsets, so they do not
see native crashes and show C# frames without line numbers.

| | flightbox | Sentry (cloud) | Sentry (self-hosted) | GlitchTip |
|---|:---:|:---:|:---:|:---:|
| Stock Sentry Unity SDK and `sentry-cli` | ✅ | ✅ | ✅ | ✅ |
| Native crashes from minidumps, stack-walked | ✅ | ✅ | ✅ | ❌ |
| Mono C# frames to `File.cs:line` | ✅ | ✅ | ✅ | ❌ |
| No event quota | ✅ | ❌ | ✅ | ✅ |
| Runs on a small shared box | ✅ ~100 MiB idle | – | ❌ 16 GB RAM | ✅ |

flightbox is one Rust binary plus, for native crashes, one
[Symbolicator](https://github.com/getsentry/symbolicator) container: the engine Sentry itself
uses, so a crash shows the same stack it would in Sentry.

## Highlights

- 📥 **Drop-in ingest**: `/api/<id>/envelope/`, `/store/`, `/minidump/` (crashpad uploads,
  including sentry-native's msgpack event and breadcrumbs); DSN key auth in every form the SDKs
  use; gzip, deflate, zstd, br; events, attachments, sessions, user feedback, client reports.
- 🧭 **C# line numbers**: Mono release builds send method token + IL offset; flightbox resolves
  them with the build's Portable PDB to `File.cs:line`, with source context when the PDB embeds it.
  IL2CPP builds use the line mapping `sentry-cli` uploads.
- 💥 **Native crashes**: the minidump goes to Symbolicator with your uploaded debug files and
  Microsoft's and Unity's symbol servers: CFI stack walking, all threads, modules.
- 📦 **Debug files**: `sentry-cli debug-files upload` (chunked, `--wait`); events that arrived
  before their symbols are reprocessed when the files come in.
- 🧩 **Grouping like Sentry's**: app/system variants, exception chains, threads, parameterized
  messages, SDK fingerprints and Sentry's own stack trace rules, applied with
  [ophio](https://github.com/getsentry/ophio). Resolve, resolve in a release, ignore until a
  time / count / user count, regressions, merge and unmerge, per-project rules
  ([docs/grouping.md](docs/grouping.md)).
- 🚀 **Releases**: `sentry-cli releases new / set-commits / finalize`, `deploys new`, adoption
  per release, and suspect commits: an issue names the commits that touched the files its stack
  points at.
- ❤️ **Release health**: sessions, crash-free sessions and users per release and environment.
- 🔔 **Alerts**: new issue, regression, crash, frequency, crash-free drop; by email, to Discord,
  Slack, Microsoft Teams, Google Chat, Mattermost, Telegram, PagerDuty, or a signed webhook in
  Sentry's format ([docs/alerts.md](docs/alerts.md)).
- 🤖 **AI assistants**: an MCP server at `/mcp` and `flightbox mcp` over stdio
  ([docs/mcp.md](docs/mcp.md)).
- 🔒 **Privacy**: IPs, user names in paths (frames, modules, `Player.log`), machine names,
  sensitive keys and card numbers are scrubbed before storage; minidumps expire earlier than events.
- 🔌 **API**: Sentry-shaped JSON under `/api/0/` for everything above.

## A look around

| | |
|---|---|
| ![Overview](docs/screenshots/overview.jpg) | ![A C# exception with file and line](docs/screenshots/issue-csharp.jpg) |
| **Overview**: events and crashes over time, release health, what needs attention | **A C# exception**: Mono IL offsets resolved to `File.cs:line` with the build's Portable PDB |
| ![A native crash](docs/screenshots/issue-native.jpg) | ![Alerts](docs/screenshots/alerts.jpg) |
| **A Windows native crash** from crashpad, symbolicated with Unity's and Microsoft's symbol servers | **Alerts** by email, to Discord, Slack, Teams, Google Chat, Mattermost, Telegram, PagerDuty or a signed webhook |

The web UI is built into the binary: live issue list, keyboard shortcuts (`?`), a command palette
(`⌘K`), bulk resolve with undo, and **Settings → AI assistants** to connect an MCP client.

## Quick start

```sh
cd deploy
FLIGHTBOX_URL=https://crash.example.com docker compose up -d
docker compose logs flightbox | grep setup
```

The log shows a one-time link, `https://crash.example.com/setup?token=…`. Open it to create your
account, your studio and your first game. flightbox then walks you through connecting the game:
installing the Sentry Unity SDK, pasting the DSN, choosing what to collect (it writes the options
script for you) and uploading symbols, and it shows the first event the moment it arrives.

> [!TIP]
> Prefer the command line? `docker compose exec flightbox flightbox init --org my-studio
> --project my-game --email me@example.com --password '…'` does the same and prints the DSN and
> tokens.

**Memory**, measured with this compose setup on a Ryzen 5 7430U box: idle, flightbox 9 MiB and
Symbolicator 95 MiB; while processing a 60 MB Windows minidump, 74 MiB and 235 MiB at the peak.

### Platforms

- ✅ Windows players (Mono): managed exceptions with lines, native crashes via crashpad, app hangs
- ✅ macOS players (Mono): managed exceptions with lines; native crashes with the sentry-native backend
- 🧪 IL2CPP line numbers: implemented and tested with `sentry-cli`, not yet with a shipped IL2CPP player
- 🧪 Linux, Android, iOS and consoles

✅ Verified with real Unity players · 🧪 To be tested

<details>
<summary><b>Running without Docker, and configuration</b></summary>

<br>

`cargo build --release`, then run `target/release/flightbox` with the environment variables below
(`flightbox --help` lists them). Minidumps are stored but not symbolicated until
`FLIGHTBOX_SYMBOLICATOR_URL` points at a Symbolicator that can read the debug file store
(`$FLIGHTBOX_DATA/difs`, given to it as `FLIGHTBOX_SYMBOLICATOR_STORE_PATH`).

| Variable | Default | |
|---|---|---|
| `FLIGHTBOX_URL` | – | Public base URL (DSNs, upload URLs, alert links) |
| `FLIGHTBOX_LISTEN` | `0.0.0.0:8899` | |
| `FLIGHTBOX_DATA` | `./data` | Database, attachments, debug files |
| `FLIGHTBOX_SYMBOLICATOR_URL` | – | e.g. `http://symbolicator:3021` |
| `FLIGHTBOX_SYMBOLICATOR_STORE_PATH` | `$FLIGHTBOX_DATA/difs` | The store as Symbolicator sees it |
| `FLIGHTBOX_PUBLIC_SYMBOL_SOURCES` | `1` | Query Microsoft's and Unity's symbol servers |
| `FLIGHTBOX_MAX_ENVELOPE_MB` | `100` | Largest request accepted (Unity minidumps can exceed 60 MB) |
| `FLIGHTBOX_CAPTURE_DIR` | – | Also write every ingest request to disk (debugging) |

</details>

## Pointing a Unity game at it

Nothing in the game changes but the DSN: set it in the Sentry options asset (or at runtime in
your `SentryOptionsConfiguration`).

For the build, set `SENTRY_AUTH_TOKEN` to the organization token from `init` (or
`POST /api/0/organizations/<org>/org-auth-tokens/`). It carries the server's URL, so
`sentry-cli` talks to flightbox without `--url`. Keep the same organization and project slugs as
in your build script:

```sh
sentry-cli debug-files upload --org my-studio --project my-game --wait Library/Bee/PlayerScriptAssemblies
sentry-cli releases new "My Game@1.2.3" --org my-studio --project my-game
sentry-cli releases set-commits "My Game@1.2.3" --auto --org my-studio
sentry-cli releases finalize "My Game@1.2.3" --org my-studio --project my-game
```

Unity's engine symbols come from Unity's symbol server; upload your own native plugins' PDBs /
dSYMs with the same `debug-files upload`.

## Build from source

```sh
cargo test                                                    # unit and integration tests
SENTRY_CLI=/path/to/sentry-cli cargo test --test sentry_cli   # against the real sentry-cli
cd web && npm ci && npm run dev                               # the UI on :5173, proxying the API to :8899
```

Integration tests use envelopes recorded from a real Unity 6 player with Sentry Unity 4.8.0
(`tests/fixtures/`, scrubbed), the matching Portable PDB, sentry-native's crashpad files and a
response the real Symbolicator gave for that crash.

## How to contribute

> [!IMPORTANT]
> Where behaviour follows Sentry, Relay, Symbolicator or sentry-cli, the code says which file it
> comes from. Please keep doing that: read the reference implementation before changing protocol
> behaviour, and test with real Unity data. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Out of scope

Performance tracing, profiling, session replay, cron and uptime monitors, multi-tenant hosting.

## License

flightbox is licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT), at your option.

One file is not: `src/grouping/sentry-enhancements.txt` is Sentry's stack trace rule file, copied
verbatim so grouping matches Sentry's. It keeps its own license, the
[Functional Source License 1.1 with Apache 2.0 future license](https://github.com/getsentry/sentry/blob/master/LICENSE.md)
(FSL-1.1-Apache-2.0), as its header says.

Unless you state otherwise, any contribution you submit for inclusion in flightbox is dual
licensed as above, without additional terms or conditions.
