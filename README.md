<p align="center"><img src="docs/logo.svg" width="72" alt=""></p>
<h1 align="center">flightbox</h1>
<p align="center">
  Self-hosted crash reporting for Unity games.<br>
  Works with the stock Sentry SDK, sees native crashes, gives C# stack traces with line numbers,<br>
  and runs as one small binary.
</p>

<p align="center"><img src="docs/screenshots/issues.jpg" alt="The issue list: errors and crashes with trends, events and players"></p>

A small, self-hosted crash and error collector for Unity games. It accepts the stock Sentry SDKs
(Sentry Unity, `sentry-cli`) as they are, resolves native crashes (minidumps) and Mono C# stack
traces down to file and line, and is designed to run on a single small machine. Point the game's
DSN at it and nothing else changes.

Not affiliated with or endorsed by Sentry. It speaks Sentry's open SDK protocol.

## Why

Cloud Sentry's quota grows with the player count; when it runs out, events are dropped until the
period resets and crashes become invisible. Self-hosted Sentry needs 40+ containers and 16 GB of
RAM. Lighter Sentry-compatible servers do not process minidumps or Mono IL offsets, so they do not
see native crashes and show C# frames without line numbers.

flightbox is one Rust binary plus, for native crashes, one [Symbolicator](https://github.com/getsentry/symbolicator)
container: the engine Sentry itself uses, so a crash shows the same stack it would in Sentry.

## What it does

- **Ingest** – `/api/<id>/envelope/`, `/store/`, `/minidump/` (crashpad uploads, including
  sentry-native's msgpack event and breadcrumbs); DSN key auth in every form the SDKs use; gzip,
  deflate, zstd, br; events, attachments, sessions, user feedback, client reports. Rate limits
  answer like Relay (`429`, `Retry-After`, `X-Sentry-Rate-Limits`), per DSN key and as per-project
  spike protection.
- **C# line numbers** – Mono release builds send method token + IL offset; flightbox resolves them
  with the build's Portable PDB to `File.cs:line` (and source context where the PDB embeds it).
- **Native crashes** – the minidump goes to Symbolicator with the uploaded debug files, Microsoft's
  and Unity's symbol servers: CFI stack walking, all threads, modules.
- **Debug files** – `sentry-cli debug-files upload` (chunked, `--wait`); events that arrived
  before their symbols are reprocessed when the files come in.
- **Releases** – `sentry-cli releases new / set-commits / finalize`, `deploys new`, adoption per
  release. **Suspect commits**: `set-commits --auto` from the build's git checkout sends each
  commit's changed files, and an issue names the commits that touched the files its stack points at.
- **Grouping** – Sentry's strategies (app/system variants, exception chains, threads, messages
  with parameterization, SDK fingerprints) with Sentry's own stack trace rules, applied with
  [ophio](https://github.com/getsentry/ophio). Issue states: resolved, resolved in a release or
  the next release, ignored until a time / count / user count / escalation, regressions, merges and
  unmerge; per-project fingerprint and stack trace rules in Sentry's syntax ([docs/grouping.md](docs/grouping.md)).
- **Release health** – sessions, crash-free sessions and users per release and environment.
- **Alerts** – new issue, regression, crash, frequency, crash-free drop; delivered by email, to
  Discord, Slack, Microsoft Teams, Google Chat, Mattermost, Telegram, PagerDuty, or your own
  server as a signed webhook in Sentry's format, with a delivery log and test sends ([docs/alerts.md](docs/alerts.md)).
- **AI assistants (MCP)** – an MCP server at `/mcp` (and `flightbox mcp` over stdio): Claude
  Code, Cursor, VS Code and other clients can search issues, read stack traces with file and line,
  check release health and resolve issues ([docs/mcp.md](docs/mcp.md)).
- **Privacy** – IPs, user names in paths (frames, modules, `Player.log`), machine names, sensitive
  keys and card numbers are scrubbed before storage; minidumps expire earlier than events.
- **API** – Sentry-shaped JSON under `/api/0/` for everything above (issues search, events,
  tags, attachments, feedback, releases, keys, members, tokens, alert rules).

## A look around

| | |
|---|---|
| ![Overview](docs/screenshots/overview.jpg) | ![A C# exception with file and line](docs/screenshots/issue-csharp.jpg) |
| **Overview**: events and crashes over time, release health, what needs attention | **A C# exception**: Mono IL offsets resolved to `File.cs:line` with the build's Portable PDB |
| ![A native crash](docs/screenshots/issue-native.jpg) | ![Alerts](docs/screenshots/alerts.jpg) |
| **A Windows native crash** from crashpad, symbolicated with Unity's and Microsoft's symbol servers | **Alerts** by email, to Discord, Slack, Teams, Google Chat, Mattermost, Telegram, PagerDuty or a signed webhook |

The web UI is built into the binary: live issue list, keyboard shortcuts (`?`), a command palette
(`⌘K`), bulk resolve with undo, and **Settings → AI assistants** to connect Claude Code, Cursor or
VS Code over [MCP](docs/mcp.md).

## Running it

```sh
cd deploy
FLIGHTBOX_URL=https://crash.example.com docker compose up -d
docker compose logs flightbox | grep setup
```

The log shows a one-time link, `https://crash.example.com/setup?token=…`. Open it to create your
account, your studio and your first game; flightbox then walks you through connecting the game:
installing the Sentry Unity SDK, pasting the DSN, choosing what to collect (it writes the options
script for you), uploading symbols, and it shows the first event the moment it arrives. More games
are added from the project menu.

Prefer the command line? `docker compose exec flightbox flightbox init --org my-studio
--project my-game --email me@example.com --password '…'` does the same and prints the DSN and
tokens.

Memory, measured with this compose setup on a Ryzen 5 7430U box: idle, flightbox 9 MiB and
Symbolicator 95 MiB; while processing a 60 MB Windows minidump (Unity player symbols fetched from
Unity's symbol server), 74 MiB and 235 MiB at the peak.

Without Docker: `cargo build --release`, then run `target/release/flightbox` with the environment
variables below (`flightbox --help` lists them). Minidumps are stored but not symbolicated until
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
| `FLIGHTBOX_CAPTURE_DIR` | – | Also write every ingest request to disk (debugging) |

## Pointing a Unity game at it

Nothing in the game changes but the DSN: set it in the Sentry options asset (or at runtime in
your `SentryOptionsConfiguration`).

For the build, set `SENTRY_AUTH_TOKEN` to the organization token from `init` (or
`POST /api/0/organizations/<org>/org-auth-tokens/`). It carries the server's URL, so
`sentry-cli` talks to flightbox without `--url`; keep the same organization and project slugs as
in your build script:

```sh
sentry-cli debug-files upload --org my-studio --project my-game --wait Library/Bee/PlayerScriptAssemblies
sentry-cli releases new "My Game@1.2.3" --org my-studio --project my-game
sentry-cli releases set-commits "My Game@1.2.3" --auto --org my-studio
sentry-cli releases finalize "My Game@1.2.3" --org my-studio --project my-game
```

Native symbols: Unity's engine symbols come from Unity's symbol server; upload your own native
plugins' PDBs / dSYMs with the same `debug-files upload`.

## Development

```sh
cargo test                                   # unit and integration tests
SENTRY_CLI=/path/to/sentry-cli cargo test --test sentry_cli   # against the real sentry-cli
cd web && npm ci && npm run dev              # the UI on :5173, proxying the API to :8899
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the rest.

Integration tests use envelopes recorded from a real Unity 6 player with Sentry Unity 4.8.0
(`tests/fixtures/`, scrubbed), the matching Portable PDB, sentry-native's crashpad files and a
response the real Symbolicator gave for that crash.

Where behaviour follows Sentry, Relay, Symbolicator or sentry-cli, the code says which file it
comes from. `src/grouping/sentry-enhancements.txt` is Sentry's stack trace rule file, copied
verbatim under the FSL (see its header).

## Out of scope

Performance tracing, profiling, session replay, cron and uptime monitors, multi-tenant hosting,
issue tracker integrations (Jira, GitHub Issues).

## License

flightbox is licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT), at your option.

One file is not: `src/grouping/sentry-enhancements.txt` is Sentry's stack trace rule file, copied
verbatim so grouping matches Sentry's. It keeps its own license, the
[Functional Source License 1.1 with Apache 2.0 future license](https://github.com/getsentry/sentry/blob/master/LICENSE.md)
(FSL-1.1-Apache-2.0), as its header says.

Unless you state otherwise, any contribution you submit for inclusion in flightbox is dual
licensed as above, without additional terms or conditions.

