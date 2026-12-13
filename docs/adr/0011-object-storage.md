# ADR-0011: Object storage

- Status: deferred (decided in M1 with attachments)
- Date: 2026-12-13

## Direction

A narrow server-side interface — `put(stream, limits) -> ObjectKey`, `get(key) ->
stream`, `delete(key)`, `head(key)` — with two implementations: local filesystem (default
for single-machine self-hosting) and S3-compatible. The `object_store` crate is a
candidate, pending a license and dependency review. Objects are content-addressed
internally. Access always goes through authorized server endpoints, or short-lived signed
URLs scoped to one object. Downloads use `Content-Disposition: attachment` unless the type
is on a safe-preview allowlist. A size and type policy, and a quarantine/scan hook, are
defined before uploads ship.
