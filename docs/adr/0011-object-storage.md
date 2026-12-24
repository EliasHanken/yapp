# ADR-0011: Object storage

- Status: accepted (M1 slice 7, 2026-12-13); the direction below is kept for context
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

## Decision (M1 slice 7)

- **Own narrow interface, no `object_store` yet.** `storage::ObjectStore` has `receive` (stream, size limit, screen) followed by `keep` (record), `open` and `delete`, with one backend: local disk under `--data-dir/objects`. An S3-compatible backend becomes a second variant when someone needs it; callers don't change. This avoids a large dependency for one backend.
- **Keyed by attachment id, not content.** Content addressing would deduplicate, but it needs reference counting to delete safely, and it can reveal that someone else uploaded the same file (by timing or size). For M1, each upload is its own object. This can be revisited with quotas.
- **Uploads stage, then are screened, then stored.** The body streams to `incoming/<id>.part` under a hard size limit. The screen sees the complete file before it becomes an object, and what it refuses never becomes one. Storing the file and recording its row happen in one task that outlives the request, so a client that hangs up can't leave a file without a row. Today the screen decides the type from the bytes (`crates/picture-size`: sizes and frames; only a GIF's frames are decoded, within limits). What takes time or memory is looked at a few files at once, one of each person's. A sticker is looked at when it's added, and by the running server once more before it's sent on, so the rules of the newest version count. A malware scan plugs in at the same point.
- **Access only through authorized endpoints.** There are no signed URLs yet. `GET /v1/attachments/{id}` checks channel read access every time, and its headers follow the threat model (T11).
- **Lifecycle.** Unsent uploads are swept after 24 h (hourly). Deleting a message deletes its files, rows first, then bytes. A leftover object without a row is unreachable.
