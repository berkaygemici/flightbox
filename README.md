# flightbox

A small, self-hosted crash and error collector for Unity games. It accepts the stock Sentry SDKs
(Sentry Unity, `sentry-cli`) as they are, resolves native crashes (minidumps) and Mono C# stack
traces down to file and line, and is designed to run on a single small machine.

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
- **Releases** – `sentry-cli releases new / set-commits / finalize`, `deploys new`.
- **Grouping** – Sentry's strategies (app/system variants, exception chains, threads, messages
  with parameterization, SDK fingerprints) with Sentry's own stack trace rules, applied with
  [ophio](https://github.com/getsentry/ophio). Issue states: resolved, resolved in a release or
  the next release, ignored until a time / count / user count / escalation, regressions, merges.
- **Release health** – sessions, crash-free sessions and users per release and environment.
- **Alerts** – new issue, regression, crash, frequency, crash-free drop; delivered to Discord,
  Slack, Microsoft Teams, Google Chat, Mattermost, Telegram, or your own server as a signed
  webhook in Sentry's format, with a delivery log and test sends ([docs/alerts.md](docs/alerts.md)).
- **AI assistants (MCP)** – an MCP server at `/mcp` (and `flightbox mcp` over stdio): Claude
  Code, Cursor, VS Code and other clients can search issues, read stack traces with file and line,
  check release health and resolve issues ([docs/mcp.md](docs/mcp.md)).
- **Privacy** – IPs, user names in paths (frames, modules, `Player.log`), machine names, sensitive
  keys and card numbers are scrubbed before storage; minidumps expire earlier than events.
- **API** – Sentry-shaped JSON under `/api/0/` for everything above (issues search, events,
  tags, attachments, feedback, releases, keys, members, tokens, alert rules).

## Running it

```sh
cd deploy
FLIGHTBOX_URL=https://crash.example.com docker compose up -d
docker compose exec flightbox flightbox init \
    --org my-studio --project my-game --email me@example.com --password 'a long password'
```

`init` prints the project's DSN, a personal API token and an organization token for build
machines.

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
```

Integration tests use envelopes recorded from a real Unity 6 player with Sentry Unity 4.8.0
(`tests/fixtures/`, scrubbed), the matching Portable PDB, sentry-native's crashpad files and a
response the real Symbolicator gave for that crash.

Where behaviour follows Sentry, Relay, Symbolicator or sentry-cli, the code says which file it
comes from. `src/grouping/sentry-enhancements.txt` is Sentry's stack trace rule file, copied
verbatim under the FSL (see its header).

## Out of scope

Performance tracing, profiling, session replay, cron and uptime monitors, multi-tenant hosting,
issue tracker integrations (Jira, GitHub Issues).
