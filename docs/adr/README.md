# Architecture decision records

One decision per file, numbered, never deleted. A superseded ADR links to its successor.
Statuses: **proposed** (awaiting review), **accepted**, **open** (decision pending
evidence), **deferred** (direction recorded, decided at a later milestone),
**superseded**.

| ADR | Title | Status |
|---|---|---|
| [0001](0001-licensing.md) | Licensing and dependency policy | accepted |
| [0002](0002-server-stack.md) | Server stack and process model | proposed |
| [0003](0003-identifiers.md) | Identifiers | proposed |
| [0004](0004-sync-and-ordering.md) | Message ordering, idempotency and sync | proposed |
| [0005](0005-client-core-and-cache.md) | Portable client core and SQLite cache | proposed |
| [0006](0006-m0-auth-and-sessions.md) | M0 authentication and sessions | proposed |
| [0007](0007-wire-protocol.md) | Wire protocol and versioning | proposed |
| [0008](0008-desktop-ui-framework.md) | Desktop UI framework | accepted: GPUI (founder, 2026-12-13) |
| [0009](0009-media-sfu.md) | Voice and media stack | accepted |
| [0010](0010-extension-model.md) | Extension model | superseded by ADR-0016 |
| [0011](0011-object-storage.md) | Object storage | deferred |
| [0012](0012-repository-workflow.md) | Repository workflow, protection and conventions | accepted (founder, 2026-12-14) |
| [0013](0013-calls-in-conversations.md) | Calls in direct messages and groups | proposed |
| [0014](0014-gifs-in-composed-messages.md) | GIFs in composed messages | proposed |
| [0015](0015-threads.md) | Threads | accepted (founder, 2026-12-15) |
| [0016](0016-extensions.md) | The extension model | accepted (founder, 2026-12-16) |
| [0017](0017-public-server-operations.md) | Operating the public server | proposed (host approved by the founder, 2026-12-17) |
| [0018](0018-auto-updater.md) | The auto-updater: our own, signed manifest, rollback and freeze protection | accepted (2026-12-17) |
| [0019](0019-play-runtime.md) | YAPP Play, the game runtime | accepted (founder, 2026-12-24) |
| [0020](0020-personal-ai-tokens-and-mcp.md) | Personal AI tokens and the MCP server (the AI decision record, part 1) | accepted (founder, 2026-12-20) |
| [0021](0021-web-games.md) | Web games, and designs in a page, run in a program of their own | accepted (founder, 2026-12-24), designs added 2026-12-29 |
| [0022](0022-agents.md) | Agents, and what they may write (the AI decision record, part 2) | accepted (founder, 2026-12-28), changed 2026-12-29 |

Template: [0000-template.md](0000-template.md).
