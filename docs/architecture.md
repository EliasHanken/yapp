# Architecture

Status: M0 draft. Describes the target shape and what M0 actually builds. Decisions are
recorded in [ADRs](adr/); this document summarises them and must not contradict them.

## Target shape

```mermaid
flowchart TB
  D[Desktop UI] --> C[Portable Rust client core]
  C --> L[(SQLite cache and outbox)]
  C -->|HTTPS and WebSocket| G[Axum application and realtime gateway]
  G --> A[Auth / roles / workspace / messaging]
  A --> P[(PostgreSQL + transactional outbox)]
  A --> O[Local or S3 object storage]
  G --> E[Event dispatcher and module API]
  E --> W[Isolated workers: bots / connectors / workflows / MCP]
  G -->|short-lived scoped media credentials| M[Media control]
  C -->|WebRTC encrypted media| S[SFU and TURN]
  M --> S
```

Four planes share identity and authorization contracts, but not process lifetimes or
resource pools:

| Plane | Responsibility | Arrives |
|---|---|---|
| Control | Accounts, sessions, workspaces, permissions, messaging, sync | M0–M1 |
| Media | Voice, video, screen share via SFU/TURN with scoped short-lived tokens | M2a/M2b |
| Extension execution | Bots, connectors, workflows, MCP, WASM components | M3, M8, M9 |
| Experience simulation | Isolated game runtimes with their own quotas | M6 |

A slow extension, upload or game must never degrade chat or calls.

## What M0 builds

```mermaid
flowchart LR
  subgraph Desktop["Desktop prototypes (one is chosen at the end of M0)"]
    GP[apps/desktop-gpui]
    TA[apps/desktop-tauri<br/>Rust shell + React webview]
  end
  CLI[apps/cli]
  GP --> CC
  TA --> CC
  CLI --> CC
  CC[crates/client-core<br/>sync engine, SQLite cache, outbox] --> PR[crates/protocol]
  CC --> DO[crates/domain]
  CC <-->|HTTP JSON /v1 + WebSocket /v1/gateway| SV
  SV[apps/server<br/>Axum + SQLx] --> PG[(PostgreSQL)]
  SV --> PR
  PR --> DO
  FX[crates/fixtures] --> CC
```

| Crate / app | Licence | Responsibility | May depend on |
|---|---|---|---|
| `crates/domain` | Apache-2.0 OR MIT | IDs, entities, validation rules. No IO, UI or DB. | serde, uuid, thiserror |
| `crates/protocol` | Apache-2.0 OR MIT | Versioned wire types (HTTP DTOs, gateway frames), protocol version and features | domain, serde |
| `crates/client-core` | Apache-2.0 OR MIT | Portable client: auth, sync engine, SQLite cache, outbox, typed state and commands for UIs | domain, protocol, tokio, rusqlite, reqwest, tokio-tungstenite |
| `crates/fixtures` | Apache-2.0 OR MIT | Deterministic, seeded test and benchmark data | domain |
| `apps/server` | AGPL-3.0-only | HTTP API, realtime gateway, auth, authz, persistence | domain, protocol, axum, sqlx |
| `apps/cli` | AGPL-3.0-only | Headless client for demos, tests and seeding | client-core |
| `apps/desktop-gpui` | AGPL-3.0-only | GPUI prototype | client-core, gpui |
| `apps/desktop-tauri` | AGPL-3.0-only | Tauri + React prototype | client-core, tauri |
| `benchmarks/load` | AGPL-3.0-only | Server connection and message-rate load generator | client-core or protocol |

Rules:

- Domain types have no UI, network or database dependencies.
- UIs consume typed client-core state and commands. They never speak the wire protocol or
  touch SQLite directly.
- Permissively licensed crates must not depend on AGPL crates.
- The server is a modular monolith. Its auth, authz, messaging and gateway parts are
  modules inside `apps/server` until a second consumer or a process boundary justifies a
  separate crate.

## Messaging and sync model (M0)

Full detail is in [ADR-0004](adr/0004-sync-and-ordering.md).

- **Write path:** a client puts the message in its local SQLite outbox together with an
  optimistic row, in one transaction, keyed by a client-generated `client_message_id`.
  It sends `POST /v1/channels/{id}/messages`. The server, in one Postgres transaction,
  checks authorization, locks the channel row, assigns `seq = last_seq + 1`, inserts the
  message, and commits. It replies only after the commit. A retry with the same
  `(author, client_message_id)` returns the original message, so it never creates a
  duplicate.
- **Ordering:** each channel has a gap-free sequence number. Seq order is commit order,
  because seq is assigned while the transaction holds the channel row lock.
- **Live path:** after commit, the server publishes to an in-process hub. Each gateway
  connection has a bounded queue. A consumer that falls behind is disconnected with
  `resync_required` rather than slowing everyone else down.
- **Resume:** on (re)connect the client sends `{channel_id: last_seq}` for the channels it
  caches. The server replays `seq > last_seq` for channels the user is still authorized
  to read, up to a cap. Past the cap it tells the client to page history over HTTP. The
  client deduplicates by `(channel_id, seq)` and treats a seq jump as a gap to backfill.
- **Presence and typing** are lossy ephemeral signals, never durable history. Not in M0.

## Security posture (M0)

M0 uses local test accounts only. The server binds to loopback by default and refuses a
non-loopback bind without TLS unless an explicit development flag is set. Every query,
command and subscription checks authorization on the server. A resource the caller cannot
see answers `404`, not `403`, so its existence does not leak. See the
[threat model](security/threat-model.md).

## Deliberately absent

No Kubernetes, message broker, federation, distributed database, custom transport,
binary codec, or generic plugin abstraction. Each needs a measured reason to appear. A
broker (NATS/JetStream or similar) arrives only when multi-node delivery requires it.
