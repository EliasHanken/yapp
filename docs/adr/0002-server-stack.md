# ADR-0002: Server stack and process model

- Status: proposed
- Date: 2026-12-13

## Context

We need one modular Rust application server that is boring, measurable and easy to
self-host on a single machine. Media is a separate service (ADR-0009). The brief says to
start without Kubernetes, a broker, federation or a distributed database.

## Decision

- **Language/toolchain:** stable Rust, pinned in `rust-toolchain.toml` (1.100.0 at time of
  writing), edition 2024, committed `Cargo.lock`.
- **Runtime/HTTP:** Tokio 1.x, Axum 0.8, tower-http for body limits, timeouts and tracing.
- **Database:** PostgreSQL 18, pinned by image digest in `deployment/compose.dev.yaml`.
  18 rather than 19 because 18 has had a year of point releases. Revisit at M1. Accessed
  via SQLx 0.9 with **runtime-checked queries** (`sqlx::query_as` with `FromRow`). We
  don't use the compile-time `query!` macros, so the build doesn't need a live database
  or an offline `.sqlx` cache. Integration tests run against a real Postgres.
- **Migrations:** SQLx migrations embedded in the binary, applied at startup behind
  `--migrate`, and always forward-only.
- **Process model:** one `yapp-server` binary. Modules (auth, authz, messaging, gateway)
  are Rust modules communicating by direct calls. Post-commit fanout uses an in-process
  hub (ADR-0004). No broker until multi-node delivery is needed.
- **Resource discipline:** every queue is bounded, request bodies are limited,
  per-request timeouts apply, and shutdown is graceful (stop accepting, close gateways
  with a reconnect hint, drain in-flight requests within 10 s).
- **Observability:** `tracing` with JSON or pretty output. Secrets and message bodies are
  never logged. OpenTelemetry export is deferred to M1.
- **TLS:** rustls when it arrives. M0 is loopback-only plain HTTP (ADR-0006).

## Alternatives considered

- **SQLx compile-time macros:** stronger checking, but the build depends on a live database
  or an offline cache that has to be kept in sync. We may adopt them once the schema
  stabilises.
- **Diesel / SeaORM:** heavier abstractions, and they make the explicit transaction and
  locking control that ADR-0004 needs harder to see.
- **Actix-web:** capable, but Axum fits the Tokio/tower ecosystem we use for everything
  else.
- **SQLite on the server:** simpler, but weaker concurrent-writer story and no
  production-grade replication. It stays an option for tiny self-hosts later.

## Consequences

- Self-hosting needs Postgres from day one, via compose.
- Query and schema mismatches surface in integration tests rather than at compile time,
  so integration coverage is mandatory for every repository function.
