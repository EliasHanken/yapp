# ADR-0005: Portable client core and SQLite cache

- Status: proposed
- Date: 2026-12-13

## Context

Both UI candidates, the CLI and a future mobile client must share one implementation of
auth, sync, caching and outbox logic. UIs should render typed state and issue typed
commands, and know nothing about the wire protocol or storage.

## Decision

- **`crates/client-core`** (Apache-2.0 OR MIT) owns a Tokio runtime handle, the HTTP and
  gateway connections, the SQLite cache and the outbox. Its public API is a
  `ClientHandle` with async commands and a broadcast stream of `ClientEvent`s. Read
  queries for rendering (pages of messages and channel lists) are synchronous and run
  against a read connection, so a UI can fetch a viewport window inside a frame budget.
  The exact API is in the M0 plan, Task 7–8.
- **SQLite via `rusqlite` with the `bundled` feature.** This gives the same SQLite version
  with FTS5 on every OS. WAL mode and `synchronous=NORMAL`. One **writer thread** owns the
  write connection and receives jobs over a channel. Up to 4 read-only connections serve
  queries.
- **One cache file per (instance origin, user):**
  `<platform data dir>/yapp/instances/<hex(sha256(origin))[0..16]>/<user_id>.sqlite3`,
  created with user-only permissions on Unix. Logout deletes it, once no other client on
  this computer uses it (threat model T9). This prevents account mixing and keeps
  multi-instance support simple. `yapp-cli` has a folder of its own, `yapp-cli` beside
  `yapp`: with one for both, signing out of one deleted what the other kept.
- **Schema migrations** use `PRAGMA user_version` plus forward-only embedded SQL. A
  cache with a higher version is a newer YAPP's: it's refused before anything is written, and
  the app says that it's the older one (#912). No released cache is deleted and rebuilt: it holds
  what the server doesn't have, such as unsent messages, drafts and this device's settings.
- **What was last seen of people** (#835) is kept in one table, `remembered`, by kind and
  place, so a screen can draw it before the server answers. It's replaced by each answer,
  forgotten by triggers with what it came from, and never says what someone may do.
  An answer asked for before a newer one, or before you left, changes nothing.
- **Deleted is overwritten:** `secure_delete` is on, for the FTS5 index too, and the writer
  empties the write-ahead log once its queue is empty after something was deleted or
  forgotten, and when the store is opened. Otherwise both files keep it until the space
  is used again.
- **Local search:** an FTS5 virtual table over cached message bodies, for the search
  overlay. Server search is M1.
- **HTTP:** `reqwest` with rustls. **WebSocket:** `tokio-tungstenite` with rustls.
  Reconnect uses backoff from 250 ms to 30 s with full jitter, so a server restart doesn't
  cause a thundering herd. In a call it waits at most 3 s: after a restart the server gives
  seats back only for a moment (ADR-0013), and few are in a call at once.

## Alternatives considered

- **`sqlx` with SQLite:** async, but its pooled-async model adds overhead, and its bundled
  FTS5 support is less direct. rusqlite on a dedicated thread is predictable.
- **Per-UI implementations of sync:** this would double the bug surface and invalidate the
  UI comparison.
- **An embedded KV store (sled, redb):** no FTS and no ad-hoc query; SQLite is the proven
  choice for chat caches.

## Consequences

- UI apps embed a Tokio runtime. GPUI has its own executor, so client-core events are
  bridged into it. Tauri emits them to the webview. The bridging code is the only
  per-UI sync code.
- The cache is unencrypted at rest in M0 (threat model T8). OS-keychain-wrapped encryption
  (for example SQLCipher or page-level encryption) is evaluated in M1.
