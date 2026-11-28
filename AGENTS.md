# Working on flightbox

Notes for contributors, human or AI. Read `README.md` first for what the service does.

## Commands

```sh
cargo build --release
cargo test                                            # everything that needs no external service
SENTRY_CLI=/path/to/sentry-cli cargo test --test sentry_cli   # the real sentry-cli against the API
cargo run -- --help                                   # CLI and environment variables
```

Run the server locally: `FLIGHTBOX_DATA=./data FLIGHTBOX_URL=http://127.0.0.1:8899 cargo run -- init --org o --project p --email you@example.com --password '...'`, then `cargo run`.
For native crashes add a Symbolicator (`docker run -p 3021:3021 -v $PWD/data/difs:/difs:ro ghcr.io/getsentry/symbolicator run`) and set `FLIGHTBOX_SYMBOLICATOR_URL=http://127.0.0.1:3021 FLIGHTBOX_SYMBOLICATOR_STORE_PATH=/difs`.

## Layout

| Path | What |
|---|---|
| `src/server.rs` | Ingest endpoints (`/api/<id>/envelope|store|minidump/`): auth, decode, rate limit, spool |
| `src/envelope.rs`, `auth.rs`, `decode.rs` | Envelope format, DSN auth, request body encodings |
| `src/worker.rs` | Job queue (spooled envelopes, reprocessing, hourly retention) |
| `src/process/` | Event pipeline: `normalize`, `managed` (Portable PDB lines), `native` (Symbolicator), `scrub`, `issues` (save + issue state), `sessions` |
| `src/grouping/` | Grouping strategies; `sentry-enhancements.txt` is Sentry's rule file, applied with ophio |
| `src/difs.rs`, `dotnet.rs` | Debug file store (Symbolicator's unified layout), PDB line tables |
| `src/api/` | `/api/0/...`: sentry-cli endpoints (`difs`, `releases`), `issues`, `search`, `projects`, `users`, `alert_rules`, `tokens`, `setup` (first-run account creation with the logged one-time token) |
| `src/alerts.rs` | Alert rules: when they fire, the delivery log |
| `src/mcp.rs` | MCP server (`/mcp`, both protocol eras) and the `flightbox mcp` stdio bridge; tools call the API in-process with the caller's token |
| `src/notify.rs` | Alert channels: one pure payload builder per channel, signed webhooks, retries |
| `src/ratelimit.rs`, `retention.rs`, `reprocess.rs` | As named |
| `src/db.rs` | SQLite schema (append-only migrations in `SCHEMA`) and shared queries |
| `tests/` | Integration tests through the HTTP router; `tests/common` is the harness |
| `deploy/` | Docker compose with Symbolicator |

## Conventions

- **Compatibility is defined by the reference implementations.** Before changing protocol
  behaviour, read how Relay, Sentry, Symbolicator, sentry-cli or the Sentry SDKs do it, and name
  the source file in a comment or the commit message. Do not invent formats.
- **Real data in tests.** Fixtures come from real SDK traffic (recorded with
  `FLIGHTBOX_CAPTURE_DIR`), scrubbed of personal data and kept small. Never commit real players'
  data, minidumps from real machines, or anyone's debug files but the test project's.
- **A fix comes with a test that fails without it.**
- **Schema changes** append a new entry to `SCHEMA` in `src/db.rs`; never edit an applied one.
- **Memory matters**: the service runs on small shared machines. Avoid unbounded caches and
  holding more than one large upload in memory per request.
- Commit messages follow Conventional Commits (`feat:`, `fix:`, `test:`, `docs:`, ...).

## Gotchas

- Event ids arrive with or without dashes; they are stored as 32 lowercase hex chars.
- Frames are stored caller first (Sentry's order); Symbolicator answers crashing frame first.
- Unity's Mono PDBs map paths with `-pathmap`, and embed only generated sources.
- sentry-native's breadcrumb files are streams of msgpack values, not one value.
- Crashpad uploads gzip-compressed, chunked multipart bodies; minidumps are never answered 429.
