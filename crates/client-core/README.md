# yapp-client-core

The portable YAPP client core ([ADR-0005](../../docs/adr/0005-client-core-and-cache.md)):
everything a client does except drawing. The desktop app and the CLI build on it; a future
mobile or web client would too. License: Apache-2.0 OR MIT.

- **`client`**: the public API. UIs read typed state and call commands; they never see
  HTTP, the gateway or SQL.
- **`cache`**: the local SQLite cache and outbox. A message you send is written here first
  with a stable idempotency key, so it survives going offline and never arrives twice.
- **`engine`**: background sync. Keeps the gateway connected, delivers the outbox, fills
  gaps in history after a reconnect, and applies live events (ADR-0004).
- **`api`**: typed HTTP calls to the server.
- **`session`**: the saved session per server, in the OS keychain or a user-only file.
- One module per feature (`presence`, `voice`, `gifs`, `search`, `reads`, …).
- **`call`**: voice audio. A port (`CallEngine`) to the media server, and the task that
  keeps a call connected while this device holds a voice seat. The LiveKit adapter is
  `crates/media-livekit`, so this crate never links a WebRTC stack.

## Tests

`tests/` drives a real server (from `apps/server`, against the Postgres in
`DATABASE_URL`) with one or more clients, including offline sends, reconnects and several
devices per account. Wait for state with the `eventually` helper in `tests/support`, never a
sleep.
