# Architecture

How YAPP is put together, and [where to look](#where-to-look) for what you want to change.
Decisions and their reasons are in the [ADRs](adr/README.md); this page sums them up and must
not contradict them. Checked against the code on 2026-12-23.

## The shape

```mermaid
flowchart TB
  D["apps/desktop-gpui<br/>the app"] --> C["crates/client-core<br/>sync, cache, outbox"]
  CLI["apps/cli"] --> C
  D --> ML["crates/media-livekit<br/>calls and shares"]
  C --> L[(SQLite on your device)]
  C -->|"HTTPS and WebSocket"| S["apps/server"]
  S --> P[(PostgreSQL)]
  S --> O["Files on disk"]
  S -->|"who may join which room"| LK["LiveKit<br/>media server"]
  ML -->|"WebRTC: voice and video"| LK
  B["Bots: ours and anyone's"] -->|"bot API and gateway"| S
```

Four planes share identity and authorization contracts, but not process lifetimes or
resource pools:

| Plane | Responsibility | State |
|---|---|---|
| Control | Accounts, sessions, workspaces, permissions, messaging, sync | Built |
| Media | Voice, camera and screen shares through LiveKit, with short-lived passes for one room | Built |
| Extensions | Bots, webhooks and MCP. Never code of theirs inside the app or the server | Built; workflows later |
| Play | Games in a sandbox with their own limits | Later |

A slow extension, upload or game must never degrade chat or calls.

## Where to look

| You want to change… | Open |
|---|---|
| **How something looks or is clicked** | `apps/desktop-gpui/src/`: one file or folder for each part, such as `composer.rs`, `message_row/`, `thread_panel.rs`, `forum_view.rs`, `stage/` for calls. `shell.rs` is the window that holds them |
| Buttons, menus, tooltips, switches | `apps/desktop-gpui/src/ui/`. Use these before you make a new one |
| Colours, sizes, spacing | `apps/desktop-gpui/src/theme.rs` and `theme/`; the rules are in [design/](design/README.md) |
| A keyboard shortcut | the list of `KeyBinding`s in `apps/desktop-gpui/src/lib.rs` |
| A page in Settings | `apps/desktop-gpui/src/settings/`, and `settings/find.rs` so the search box finds it |
| **What the app knows and does**, whatever it looks like | `crates/client-core/src/`: `engine.rs` keeps in touch with the server, `cache/` is the SQLite copy, `composer/` is what's suggested while you type |
| Joining a call, devices, volumes | `crates/client-core/src/call/` for the rules, `crates/media-livekit/` for the sound and pictures |
| **What the server allows and stores** | `apps/server/src/`: one module for each feature. `authz.rs` says who may do what, `messaging.rs` stores messages, `gateway.rs` and `hub.rs` send news to everyone connected |
| Docs | `apps/server/src/docs/`: `tree.rs` and `access.rs` say who sees which, `live/` is typing together, `search.rs` finds words in their text. In the app `apps/desktop-gpui/src/docs/`, with the list in `page/overview/` |
| The database | a new file in `apps/server/migrations/`, never a change to an old one |
| **What the app and the server say to each other** | `crates/protocol/`; read [ADR-0007](adr/0007-wire-protocol.md) first |
| A bot of ours | `crates/official-bots/` |
| The kit people build bots with | `crates/yapp-bot/`, `examples/`, and the [guide](guides/first-bot.md) |
| `yapp-cli` and the MCP server | `apps/cli/` |
| Web games | `apps/game-window/` is the window and its walls, `crates/web-game/` what it and the app say to each other |
| Installers and updates | `packaging/`, `crates/updater/`, [ops/releasing.md](ops/releasing.md) |
| The public server | `deployment/hetzner/` |
| CI | `.github/workflows/` |

A feature people see usually touches four places, in this order: `crates/protocol`,
`apps/server`, `crates/client-core`, `apps/desktop-gpui`. Tests sit beside the code or in the
crate's `tests/` folder ([CONTRIBUTING.md](../CONTRIBUTING.md#tests)).

## Crates

| Crate or app | Licence | What it does | YAPP crates it uses |
|---|---|---|---|
| `apps/server` | AGPL-3.0-only | HTTP API, live gateway, sign-in, permissions, storage | domain, protocol, app-content, app-manifest, crash, official-bots, ogg-opus, picture-notes, picture-size, video-file, web-game |
| `apps/desktop-gpui` | AGPL-3.0-only | The desktop app (GPUI) | client-core, box-game, media-livekit, protocol, domain, app-content, app-manifest, crash, global-keys, helper-program, marks, picture-size, quiet-start, rendition, single-instance, terminal |
| `apps/desktop` | AGPL-3.0-only | The same app as a release builds it: `yapp-gpui` for size, the rest for speed | desktop-gpui |
| `apps/cli` | AGPL-3.0-only | A client without a window: scripts, tests, MCP | client-core, protocol, domain, app-manifest, fixtures, yapp-bot, mcp-lines, panel |
| `apps/term` | AGPL-3.0-only | `yapp-term`: runs a person's shell and hands its screen to the app. No network, no token | terminal |
| `apps/game-window` | AGPL-3.0-only | `yapp-game`: shows one approved web game in the system's web view, without internet, in a window of its own or as a picture for the app ([ADR-0021](adr/0021-web-games.md)) | web-game |
| `apps/agent` | AGPL-3.0-only | `yapp-agent`: joins a person's own Claude Code to YAPP as their agent, with walls around it. In no release yet (docs/plans/2026-12-29-agents-console.md) | yapp-bot, domain, mcp-lines, panel, server-address |
| `apps/panel` | AGPL-3.0-only | `yapp-panel`: keeps a panel going on its maker's computer (docs/plans/2026-12-23-app-panels.md), and lets a web game be tried without a server | yapp-bot, app-content, domain, helper-program, protocol, quiet-start, server-address, web-game |
| `apps/play` | AGPL-3.0-only | `yapp-play`, the Play box: runs a game behind two walls ([ADR-0019](adr/0019-play-runtime.md)). No network, no files, no token | box-game |
| `crates/domain` | Apache-2.0 OR MIT | IDs, types and rules. No input or output | none |
| `crates/protocol` | Apache-2.0 OR MIT | What goes over the wire, with versions | domain |
| `crates/client-core` | Apache-2.0 OR MIT | Everything a client does except drawing | domain, protocol, crash, quiet-start, server-address, terminal, updater, picture-notes, picture-size, video-file, web-game, box-game |
| `crates/media-livekit` | Apache-2.0 OR MIT | Calls, cameras and shares on LiveKit; playing voice messages, sounds and videos | client-core, protocol, ogg-opus, video-file |
| `crates/terminal` | Apache-2.0 OR MIT | A shared terminal's updates, and a viewer's checked copy | none |
| `crates/server-address` | Apache-2.0 OR MIT | Reads a server's address as people type it | none |
| `crates/mcp-lines` | AGPL-3.0-only | Reads MCP over stdio, a message on each line | none |
| `crates/helper-program` | AGPL-3.0-only | The programs beside the app that people start themselves: a copy that stays where it is, and the line for their shell | quiet-start |
| `crates/quiet-start` | Apache-2.0 OR MIT | Starts another program without a black window flashing up on Windows. A test finds one that the app starts otherwise | none |
| `crates/ogg-opus` | Apache-2.0 OR MIT | Reads and writes the files of voice messages | none |
| `crates/licences` | AGPL-3.0-only | What YAPP is built with, by whom and under which licence, with the texts packed ([ops/releasing.md](ops/releasing.md#licences-of-what-we-use)) | none |
| `crates/picture-notes` | Apache-2.0 OR MIT | Takes the hidden notes out of pictures, without encoding them again | none |
| `crates/picture-size` | Apache-2.0 OR MIT | Says how large a picture is, every part of it, and whether it can be shown | none |
| `crates/rendition` | AGPL-3.0-only | Work over every pixel of a picture: decodes someone's under limits and makes it the size it's drawn, cuts out a part of a display, makes the file | picture-size |
| `crates/video-file` | Apache-2.0 OR MIT | Reads what an MP4 or MOV video is, and writes it anew without its hidden notes, without encoding it again: for the sender, the server and before it plays | none |
| `crates/updater` | Apache-2.0 OR MIT | Checks signed updates ([ADR-0018](adr/0018-auto-updater.md)) | none |
| `crates/agent-orders` | Apache-2.0 OR MIT | Signs what an agent's owner writes to it, and checks that on the agent's computer ([signed orders](security/signed-orders.md)). Nothing uses it yet | domain, server-address |
| `crates/app-manifest` | Apache-2.0 OR MIT | Reads and checks an app's `yapp-app.toml` | domain |
| `crates/app-content` | AGPL-3.0-only | Checks what bots show: the blocks of widgets, cards and panels, and the guide to them for people's AI | domain, protocol |
| `crates/yapp-bot` | Apache-2.0 OR MIT | The kit for bots in Rust | domain, protocol |
| `crates/yapp-bot-voice` | Apache-2.0 OR MIT | For bots that play sound in a voice room, and never hear it: one stereo sound through LiveKit, sent evenly, and coming back when the connection is lost | yapp-bot, domain, protocol |
| `crates/lab` | the repository's | Seeds the test lab and the showcase (`scripts/lab.sh`, `scripts/showcase.sh`) through the public API, and is their made-up people | domain, protocol |
| `examples/demo-bot` | Apache-2.0 OR MIT | A bot to copy from | yapp-bot |
| `examples/machine` | Apache-2.0 OR MIT | For bots: asks a machine how its programs are, reads their logs, does what its list has, and keeps all that on a panel | yapp-bot |
| `examples/minecraft` | Apache-2.0 OR MIT | A bot with a panel to copy from: a game server, why it went down, and what brings it back | yapp-bot, examples/machine |
| `examples/harbor` | Apache-2.0 OR MIT | A bot with a panel to copy from: a rented server, what runs on it, and new versions | yapp-bot, examples/machine |
| `examples/server-watch` | Apache-2.0 OR MIT | A bot to copy from: one message that shows how a server is | yapp-bot |
| `examples/tour` | Apache-2.0 OR MIT | A bot with a panel to copy from: a list of things to try, ticked when done | yapp-bot |
| `examples/music` | Apache-2.0 OR MIT | A bot to change in a copy of the repository: plays songs and radio in a voice room | yapp-bot, yapp-bot-voice |
| `examples/mission-control` | Apache-2.0 OR MIT | A bot with a panel to copy from: a crew launches a pretend rocket | yapp-bot |
| `examples/workshop` | Apache-2.0 OR MIT | A bot with a panel to copy from: a pretend printer, lamps, a door and a heater | yapp-bot |
| `examples/build-line` | Apache-2.0 OR MIT | A bot with a panel to copy from: pretend builds, what's red and who fixes it | yapp-bot |
| `examples/front-desk` | Apache-2.0 OR MIT | A bot with a panel to copy from: what people need, and who's on it | yapp-bot |
| `crates/fixtures`, `crates/marks` | Apache-2.0 OR MIT | Made-up data and time marks for benchmarks | fixtures: client-core, domain, protocol |
| `crates/official-bots` | AGPL-3.0-only | YAPP's own bots, run beside the server ([ADR-0016](adr/0016-extensions.md)) | yapp-bot, domain, protocol |
| `crates/crash` | AGPL-3.0-only | Crash reports, cleaned of anything personal | protocol |
| `crates/global-keys` | AGPL-3.0-only | A shortcut that works outside the app (macOS, Windows) | none |
| `crates/single-instance` | AGPL-3.0-only | One YAPP at a time; links go to the one running | none |
| `crates/update-tool` | AGPL-3.0-only | Signs a release's updates | updater |
| `crates/game-package` | Apache-2.0 OR MIT | A game as one file that is never unpacked, for every kind of game | none |
| `crates/web-game` | Apache-2.0 OR MIT | What a web game is made of, and what the app and the game's window say to each other | game-package |
| `crates/box-game` | Apache-2.0 OR MIT | What a Play box game is made of, what it may draw, and what the app and the box say to each other | game-package, domain |
| `crates/play-pack` | Apache-2.0 OR MIT | Builds a Play box game written in Rust into one file | box-game |
| `games/pong` | Apache-2.0 OR MIT | The first game for the Play box | none |
| `benchmarks/` | AGPL-3.0-only | Measures the server (`load`) and the app (`harness`) | several |

`third_party/` holds copies of other people's crates with our changes; its README says why.

Rules:

- Domain types have no UI, network or database dependencies.
- UIs consume typed client-core state and commands. They never speak the wire protocol or
  touch SQLite directly.
- Permissively licensed crates must not depend on AGPL crates.
- The server is a modular monolith. Its auth, authz, messaging and gateway parts are
  modules inside `apps/server` until a second consumer or a process boundary justifies a
  separate crate.

## Ports and adapters

Anything we might swap (a media server, a storage service, a GIF provider, an OS
facility) sits behind a small interface that we own: a **port**. The code that speaks
to one particular product is an **adapter** behind it. YAPP's rules live on our side of
the port, never in an adapter, so swapping a product means writing one adapter, not
changing the app.

- **When:** a port goes in once a second implementation is real or planned, or the
  product behind it is a third party we may want to leave. Not "just in case": Postgres,
  for example, is used directly, on purpose.
- **Contracts stay neutral to vendors.** The wire protocol, the domain types and the
  client's API never name a vendor. Where an app must know which kind it talks to, a
  plain field says so (`MediaGrantDto.engine`), and an unknown kind reads as
  "unsupported", not as an error.
- **Rules are tested through the port.** A recording stand-in tests the rules; each
  adapter is tested only for its own formats, against a fake of its product.
- **Secrets stay in adapters.** API keys and tokens never cross a port in debug output or
  logs.

Ports today:

| Port | Where | Adapters |
|---|---|---|
| `MediaBackend`: who may be in which room | `apps/server/src/media/` | LiveKit; perhaps our own later ([research](research/own-sfu.md)) |
| `GifProvider`: GIF search | `apps/server/src/gifs/` | Klipy |
| Object store: attached files | `apps/server/src/storage.rs` | the server's disk; S3-compatible when needed |
| Token store: staying signed in | `crates/client-core/src/session.rs` | the system's keychain; a file |
| `CallEngine`: a device in a call | `crates/client-core/src/call/` | LiveKit (`crates/media-livekit`); a stand-in for tests |
| `ScreenSource`, `StillSource`, `CameraSource`: pictures to send | `crates/media-livekit/src/capture/` | each system's own (cameras: macOS and Windows so far); drawn ones for tests |
| `Notifier`: system notifications | `apps/desktop-gpui/src/notifications.rs` | each system's own |
| `GlobalKeys`: shortcuts outside the app | `crates/global-keys` | macOS, Windows |

## Messages and sync

Full detail is in [ADR-0004](adr/0004-sync-and-ordering.md).

- **Write path:** a client puts the message in its local SQLite outbox together with an
  optimistic row, in one transaction, keyed by a client-generated `client_message_id`.
  It sends `POST /v1/channels/{id}/messages`. The server, in one Postgres transaction,
  checks authorization, locks the channel row, assigns `seq = last_seq + 1`, inserts the
  message, and commits. It replies only after the commit. A retry with the same
  `(author, client_message_id)` returns the original message, so it never creates a
  duplicate.
- **Small changes that can be taken back** (a reaction, a mute, a vote, a pin, a saved
  message, a followed thread, a reminder that's done) show on the click too. Reactions
  wait for a connection as messages do (`client-core/src/waiting.rs`, #1249). The others
  aren't queued: `client-core/src/at_once.rs` keeps them in memory over what the server last said
  until it answers, and forgets them if it refuses. Use it for the next one, and never for
  deleting, permissions or removing people.
- **Ordering:** each channel has a gap-free sequence number. Seq order is commit order,
  because seq is assigned while the transaction holds the channel row lock.
- **Live path:** after commit, the server publishes to an in-process hub. Each gateway
  connection has a bounded queue. A consumer that falls behind is disconnected with
  `resync_required` rather than slowing everyone else down.
- **Resume:** on (re)connect the client sends `{channel_id: last_seq}` for the channels it
  caches. The server replays `seq > last_seq` for channels the user is still authorized
  to read, up to a cap. Past the cap it tells the client to page history over HTTP. The
  client deduplicates by `(channel_id, seq)` and treats a seq jump as a gap to backfill.
- **Presence and typing** are lossy ephemeral signals, never durable history.

## Security

The server listens on its own computer only, and refuses another address unless TLS or an
explicit development flag is set. Every request and subscription checks permission on the
server. Something you may not see answers `404`, not `403`, so nobody learns that it exists.
More in the [threat model](security/threat-model.md); report problems as
[SECURITY.md](../SECURITY.md) says.

## Deliberately absent

No Kubernetes, message broker, federation, distributed database, custom transport,
binary codec, or generic plugin abstraction. Each needs a measured reason to appear. A
broker (NATS/JetStream or similar) arrives only when multi-node delivery requires it.
