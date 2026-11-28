# AI assistants (MCP)

flightbox is a [Model Context Protocol](https://modelcontextprotocol.io) server. Connect Claude
Code, Cursor, VS Code or any other MCP client, and the assistant can look at your crashes from
your editor: find the issue that hits the most players, read its stack trace down to `File.cs:line`,
check whether the last release made things worse, and resolve the issue once the fix is in.

Asked "which unresolved issue has the most events, and where does it crash?" against the test
project, Claude Code called `list_issues` and `get_issue` and answered:

```text
MY-GAME-4 has the most events (80 events, 49 players): System.NullReferenceException.
It crashes in Inventory.NullRef at Assets/CrashLab/Inventory.cs:37, called from CrashLab.Update at CrashLab.cs:61.
```

## Connecting

The web UI walks you through it under **Settings → AI assistants**: it creates a token and fills
in the snippet for your client. By hand:

The endpoint is `https://<your flightbox>/mcp` (Streamable HTTP). It takes the same API tokens as
`sentry-cli`, sent as `Authorization: Bearer <token>`; the assistant sees exactly what the token
may see. Create a personal token under *Settings → API tokens*.

**Claude Code**

```sh
claude mcp add --transport http flightbox https://crash.example.com/mcp \
  --header "Authorization: Bearer sntryu_…"
```

**Cursor** (`~/.cursor/mcp.json`) and other clients with remote servers

```json
{ "mcpServers": { "flightbox": { "url": "https://crash.example.com/mcp", "headers": { "Authorization": "Bearer sntryu_…" } } } }
```

**VS Code** (`.vscode/mcp.json`)

```json
{ "servers": { "flightbox": { "type": "http", "url": "https://crash.example.com/mcp", "headers": { "Authorization": "Bearer sntryu_…" } } } }
```

**Clients that only run local commands** (Claude Desktop, for one): the `flightbox` binary
bridges stdio to a server.

```json
{ "mcpServers": { "flightbox": { "command": "flightbox", "args": ["mcp", "--url", "https://crash.example.com"], "env": { "FLIGHTBOX_TOKEN": "sntryu_…" } } } }
```

## Tools

| Tool | What it returns |
|---|---|
| `list_projects` | Organizations and projects the token sees |
| `get_project_overview` | Events, crashes, new issues, regressions, players affected and release health for a period, plus the most frequent unresolved issues |
| `list_issues` | Issues matching a search in Sentry's syntax (`is:crash`, `is:regressed`, `release:"my-game@1.2.0"`, `os.name:Windows`, any tag), sorted by last seen, events, players or first seen |
| `get_issue` | Status, counts, first and last seen with releases, where it happens (tag distribution), and the latest event: exception, stack trace crashing frame first (in-app frames with file:line and source, engine frames folded), breadcrumbs, device/OS/GPU/Unity context |
| `get_event` | The same for a given event (`latest`, `oldest` or an id) |
| `list_issue_events` | Recent events of an issue with release, environment, OS and device |
| `get_release_health` | Crash-free sessions and players per release; for one release, the issues first seen in it |
| `get_issue_tag_values` | How an issue's events split over one tag (OS, GPU, release, a custom tag) |
| `get_issue_chart` | Events per hour or day for an issue, to see when it started or spiked |
| `get_issue_activity` | Status changes, regressions, assignment, comments and linked tickets |
| `find_related_issues` | Other issues with the same exception type or crashing in the same function |
| `get_event_attachment` | An event's attachments: the tail of `Player.log` and other text, screenshots as images, the scene hierarchy as JSON; minidumps are only described |
| `get_usage` | Accepted, filtered, rate-limited and client-dropped events per day |
| `list_alert_rules` | The project's alert rules and where they deliver |
| `update_issue` | Resolve (now or in the next release), ignore until it escalates, reopen, assign, set priority |
| `add_issue_comment` | A comment on the issue's activity, visible to the team |
| `link_issue` | A link from the issue to its ticket (GitHub, GitLab, Jira, Linear, any URL) |

Answers are plain text written for a model to read. A tool that fails (an unknown issue, a token
without the scope) answers with `isError` and the reason, so the assistant can correct itself.

## Protocol details

- Streamable HTTP with JSON answers; no server-initiated stream (`GET /mcp` is `405`).
- Protocol versions `2024-11-05` to `2025-11-25` through `initialize`, and the stateless
  `2026-07-28` revision (`server/discover`, per-request `_meta`, `resultType`). Unsupported
  versions in `MCP-Protocol-Version` get `400` with `-32022` and the supported list.
- Requests with an `Origin` header from another site are refused (`403`), as the specification
  requires against DNS rebinding. Command-line and editor clients send none.
- The server keeps no sessions; every request carries its token.
