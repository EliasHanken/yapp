# ADR-0010: Extension model

- Status: superseded by [ADR-0016](0016-extensions.md) (decided in M3)
- Date: 2026-12-13

## Direction

1. **Remote bots/apps first:** service principals authenticated by API tokens, with
   workspace-scoped installs, admin approval, explicit scopes, signed webhooks
   (HMAC-SHA256, timestamped, rotating secrets) and versioned event payloads delivered
   at least once with delivery IDs, retries and a dead-letter queue. A bot never receives
   an event it couldn't read via the API.
2. **Declarative UI** (widgets, pages, forms) rendered by the host from a validated
   component schema. No arbitrary HTML or native code.
3. **WASM components** (Wasmtime/WIT candidate) only later, with capability-mediated I/O,
   fuel, memory and time quotas, and no ambient filesystem or network access. Never load
   untrusted native libraries.

Common manifest: ID, version, host API range, scopes, UI slots, commands, subscriptions,
config schema, resource needs. A new privilege on upgrade requires re-approval. There is
a kill switch, per-installation rate limits and audit records.

## Constraint on M0/M1 design

Server messaging code must route post-commit events through a single dispatch point (the
hub in ADR-0004). M3 subscribers then attach there, without touching messaging code.
