# Contributing

Thanks for looking. flightbox is a small project with a narrow goal: everything a Unity game team
needs from crash reporting, compatible with the stock Sentry SDKs, on a small machine. Issues and
pull requests are welcome; for anything larger than a fix, open an issue first so we can agree on
the shape.

## Setup

- Rust stable and Node 22.
- `cd web && npm ci && npm run build` once, so the UI is embedded; `npm run dev` serves it with
  live reload on :5173 and proxies `/api` to a server on :8899.
- `cargo test` runs everything that needs no external service. The sentry-cli test needs the
  binary: `SENTRY_CLI=/path/to/sentry-cli cargo test --test sentry_cli` (CI uses 3.6.2, the
  version Sentry Unity bundles).
- `cd web && npm run check && npm test` for the UI.

A local server with data: see [AGENTS.md](AGENTS.md) ("Run the server locally"), then point a
Unity build's DSN at it or replay the envelopes in `tests/fixtures/`.

## What a change needs

- **Compatibility comes from the reference implementations.** Before changing protocol behaviour
  (ingest, envelopes, sentry-cli endpoints, grouping, symbolication, webhooks), read how Relay,
  Sentry, Symbolicator, sentry-cli or the Sentry SDKs do it, and name the source file in a comment
  or the commit message.
- **A test with real data.** Fixtures come from real SDK traffic, scrubbed of personal data and
  kept small. A fix comes with a test that fails without it.
- **Light on memory.** It runs next to other services on small boxes: no unbounded caches, no
  more than one large upload in memory per request.
- **Conventional Commits** (`feat:`, `fix:`, `test:`, `docs:`, …), one idea per commit.

[AGENTS.md](AGENTS.md) has the layout of the code and the gotchas; it is written for people and
coding assistants alike.

## Privacy

Never commit minidumps from real players' machines, real player data, tokens or DSNs. Minidumps
hold pieces of a player's memory.
