# yapp-server

The YAPP server: the HTTP API (`/v1`), the realtime gateway (`/v1/gateway`), accounts and
sessions, and storage. One binary, a modular monolith on axum and PostgreSQL
([ADR-0002](../../docs/adr/0002-server-stack.md)). License: AGPL-3.0-only.

```sh
cargo run -p yapp-server -- serve --migrate  # 127.0.0.1:7171, Postgres from DATABASE_URL
cargo run -p yapp-server -- admin --help     # accounts, admins, invites
```

Options, TLS and backups: [docs/running.md](../../docs/running.md) and
[docs/self-hosting.md](../../docs/self-hosting.md).

## How it's built

- **Every request is authorized here.** `authz` holds the rule for who may see a channel;
  something you may not see is reported as not found.
- **One module per feature** (`messaging`, `workspaces`, `direct`, `reactions`, `pins`,
  `search`, `voice`, …). Each owns its tables and SQL and exposes functions; `http` and
  `gateway` call them, never another module's tables.
- **Writes, then fanout.** A change is committed first, then the `hub` delivers it to
  connected clients (ADR-0004). The gateway handshake is hello → auth → ready → resume.
- **Ports for what we don't control** (`ports`): object storage (`storage`), the GIF
  provider (`gifs`, Klipy as the adapter) and the media service (`media`, LiveKit as the
  adapter). Tests put their own small implementations behind the same ports.
- **Migrations** in `migrations/`, numbered, applied by `serve --migrate` (without it the
  server refuses to start on a database missing any). Add a new file; never edit a merged
  one.

## Tests

`tests/` holds one integration test file per feature, each starting a real server against
the Postgres in `DATABASE_URL` (see [CONTRIBUTING.md](../../CONTRIBUTING.md)). Test-only
seeding lives behind the `testing` feature.
