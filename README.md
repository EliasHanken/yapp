# YAPP

> Working codename, not a cleared brand.

A free, open-source, performance-first communication platform for desktop: talk, work, play
and build together. Self-hosted and managed instances run the same software. Native Rust
from server to pixels: an [axum](https://github.com/tokio-rs/axum) server on PostgreSQL, a
portable client core with an offline cache, and a desktop app on
[GPUI](https://www.gpui.rs).

**Status: pre-alpha.** Chat with threads, voice, cameras, screen sharing and bots work, and
test builds are out for Windows and Linux. See [the roadmap](docs/roadmap.md). Nothing here is production-ready: don't expose a server from this
repository to the internet.

## Install

**Windows** (PowerShell):

```powershell
irm https://raw.githubusercontent.com/EliasHanken/yapp/main/install.ps1 | iex
```

**Linux** (from version 0.0.3; 0.0.2 opens no window there):

```sh
curl -fsSL https://raw.githubusercontent.com/EliasHanken/yapp/main/install.sh | sh
```

**macOS:** no download yet; [build it](#quick-start) for now.

Then sign in with a server address and an invite from someone on that server. Both lines
install for your user only, without an administrator, and check the download's SHA-256. The
builds for Windows aren't signed yet. You can read the scripts first
([install.ps1](install.ps1), [install.sh](install.sh)), or take a file from
[the releases](https://github.com/EliasHanken/yapp/releases).

**To update,** run the same line again. YAPP also looks for updates by itself every six
hours and offers **Restart to update** in Settings › About, where you can check by hand too.
No version has been sent that way yet: 0.0.3 will be the first.

## What works today

- **Accounts and devices:** sign-up by invite, sessions per device, profiles with picture,
  banner and bio, presence (online, idle, do not disturb, invisible).
- **Workspaces and channels:** roles, public and private channels, topics, direct messages,
  invite links, members and moderation (remove, ban, block, audit log).
- **Messaging:** offline cache and outbox (send while offline, no duplicates on reconnect),
  editing, replies, pins, saved messages, mentions, unread state, search, typing, mutes,
  image and file attachments.
- **Expression:** reactions, an emoji picker with `:shortcode:`s, workspace custom emoji,
  sticker packs, animated GIF and WebP, GIF search with favorites and recents.
- **Threads:** replies under a message in a side panel, with drafts and unread counts.
- **Voice:** voice channels and calls in DMs (LiveKit), devices, mute and deafen, sounds,
  and ML noise suppression (DeepFilterNet3) with Off, Standard and Strong.
- **Screen sharing (in progress):** the engine is done; the in-app controls are in review
  ([M2b plan](docs/plans/2026-12-15-m2b.md)).

The desktop app is used day to day on macOS, and on Windows by a team member (chat and a
voice call across machines worked on 2026-12-15). CI builds and tests everything on Linux
and Windows. The Linux build of 0.0.2 starts without a window, so it can't be used. Since then
CI also opens the Linux app's window on X11 and Wayland, but nobody has used it on a real
Linux desktop yet.

## Quick start

You need the Rust toolchain (pinned in `rust-toolchain.toml`, installed by `rustup`) and
Docker for Postgres. [docs/running.md](docs/running.md) has every option; the short version:

```sh
docker compose -f deployment/compose.dev.yaml up -d     # Postgres for development
cargo run -p yapp-server -- serve --migrate             # API and gateway on 127.0.0.1:7171
cargo run -p yapp-server -- seed --profile demo         # demo accounts and a workspace
cargo run -p yapp-gpui                                  # the desktop app
scripts/check.sh                                        # format, lints, licenses, all tests
scripts/sandbox.sh up                                   # or: a throwaway copy, signed in
```

## Repository layout

| Path | What |
|---|---|
| [`apps/server`](apps/server) | The server: HTTP API, realtime gateway, auth, storage. A modular monolith. |
| [`apps/desktop-gpui`](apps/desktop-gpui) | The desktop app on GPUI. |
| [`apps/cli`](apps/cli) | A headless client for scripts, demos and debugging. |
| [`apps/term`](apps/term), [`crates/terminal`](crates/terminal) | `yapp-term`, which shares a terminal in a call, and what it and the app say to each other. |
| [`crates/client-core`](crates/client-core) | Portable client core: sync engine, SQLite cache and outbox. UIs build on it. |
| [`crates/protocol`](crates/protocol) | Wire protocol v1: HTTP types and gateway frames, frozen by golden tests. |
| [`crates/domain`](crates/domain) | Domain types and rules: identifiers, entities, validation. No I/O. |
| [`crates/app-manifest`](crates/app-manifest) | The app manifest (`yapp-app.toml`): parsed, validated field by field, canonical JSON out ([ADR-0016](docs/adr/0016-extensions.md)). |
| [`crates/official-bots`](crates/official-bots) | YAPP's own bots, run beside the server by `yapp-server bots`. |
| [`crates/ogg-opus`](crates/ogg-opus) | Reads and writes the files voice messages are (Ogg Opus), without a codec; the server and the app both use it. |
| `crates/fixtures`, `crates/marks`, [`benchmarks/`](benchmarks) | Deterministic benchmark data, timing marks, the harness and the load generator. |
| [`deployment/`](deployment) | Docker Compose for development. |
| [`scripts/`](scripts) | The quality gate (`check.sh`), a sandbox for testing on screen, backup and restore, benchmarks, cross-platform runs. |
| [`docs/`](docs) | Plans, decisions, reports, security and design (below). |

## Documentation

| Document | What |
|---|---|
| [`AGENT.md`](AGENT.md) | The founding brief: what YAPP is and the rules every change follows |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | How we work: branches, pull requests, tests, review |
| [`docs/conventions.md`](docs/conventions.md) | How the code is written |
| [`docs/running.md`](docs/running.md) | Running the server, the apps and the demos locally |
| [`docs/testing-on-screen.md`](docs/testing-on-screen.md) | A sandbox to click through, by hand or with Claude |
| [`docs/self-hosting.md`](docs/self-hosting.md) | Running your own server, backups and restore |
| [`docs/roadmap.md`](docs/roadmap.md) | Milestones and where each one stands |
| [`docs/plans/`](docs/plans) | Plans for each milestone, slice by slice |
| [`docs/reports/`](docs/reports) | Milestone reports with test results and measurements |
| [`docs/architecture.md`](docs/architecture.md) | Architecture and boundaries |
| [`docs/adr/`](docs/adr) | Architecture decision records |
| [`docs/security/threat-model.md`](docs/security/threat-model.md) | Threat model |
| [`docs/benchmarks/`](docs/benchmarks) | Benchmark method and results |
| [`docs/design/`](docs/design) | Design principles and tokens; [`ui-concepts.html`](ui-concepts.html) for early concepts |

## Contributing

Changes go through pull requests into `main`, reviewed by the founder, with CI green on
Linux and Windows. Start with [CONTRIBUTING.md](CONTRIBUTING.md).

## Licensing

The product (server, desktop app, CLI) is licensed under **AGPL-3.0-only**. Shared contract
crates for third-party clients and integrations (`domain`, `protocol`, `client-core`, and
later SDKs) are licensed under **Apache-2.0 OR MIT**. Each crate's `Cargo.toml` states its
license; license texts are in [`LICENSES/`](LICENSES/). See
[ADR-0001](docs/adr/0001-licensing.md).
