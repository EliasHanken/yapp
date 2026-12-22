# ADR-0007: Wire protocol and versioning

- Status: proposed
- Date: 2026-12-13

## Context

Clients and servers will be on different versions, especially across self-hosted
instances. The brief says to use JSON first, with versioned schemas and feature
negotiation, and to adopt binary codecs only when measurements justify them.

## Decision

- **HTTP JSON API** under `/v1/…`. Errors are always
  `{"error": {"code": "<snake_case>", "message": "<human text>"}}` with a matching
  status. Codes for M0: `unauthorized`, `not_found`, `invalid_request`,
  `payload_too_large`, `rate_limited`, `internal`. A forbidden resource answers
  `not_found`.
- **Gateway:** a WebSocket at `/v1/gateway`. Text frames carry JSON envelopes
  `{"t": "<type>", "d": {…}}`. Maximum frame size is 64 KiB. Server WS pings every 20 s;
  a connection with no traffic for 60 s is closed.
  - Client → server: `hello { protocol, token, features[], resume{} }`.
  - Server → client: `ready { protocol, features[], user, session_expires_at }`, then
    `message.created { message }`, `channel.reset { channel_id, latest_seq }`,
    `channel.unavailable { channel_id }`, and `resync_required {}` (sent just before
    closing a slow consumer).
- **Versioning:** `protocol` is an integer (M0 = `1`). The server supports a range and
  replies with the version it will speak, or closes with code `4001 unsupported_protocol`.
  **Features** are strings (e.g. `"resume.v1"`). The effective set is the intersection,
  so additions don't need a protocol bump.
- **Compatibility rules:** clients ignore unknown frame types and unknown fields. The
  server rejects unknown client frame types with close code `4002`. Removing or
  repurposing a field requires a protocol bump.
- **Unknown values** (amended 2026-12-17, after three features had to hide new values
  from older apps by hand): every enum and tagged union a client decodes from server
  output (HTTP answers, gateway frames, bot events) has an `Unknown` catch-all
  (`#[serde(other)]`, or a known-type list where serde can't skip the payload), and
  every place that reads one handles it: hide it (a channel of an unknown kind or
  medium), show it plainly (an unknown role reads as a member and grants nothing; an
  unknown status or presence has no dot and reads "Status unknown", never online,
  which would claim an availability nobody knows), or skip it (a frame type, a bot
  event). Never send an unknown value back, and never offer it as a choice. A value a
  newer server adds never fails a whole response, frame or connection; an unknown frame
  type is skipped and logged once per connection. **The server stays strict:** an enum
  field in a request is decoded with `yapp_protocol::strict::known`, so a value it
  doesn't know is refused (`invalid_request`) and never stored, and `deny_unknown_fields`
  on requests stays. Each catch-all has a test in `crates/protocol/tests/newer_values.rs`
  that takes a golden file, puts in a value no build knows, and decodes it.
- **Golden fixtures:** `crates/protocol/tests/golden/*.json` freezes the serialized form of
  every type. A changed golden file is a protocol change and needs review.
- **Close codes:** 4000 `auth_failed`, 4001 `unsupported_protocol`, 4002 `bad_frame`,
  4003 `resync_required`, 4004 `session_revoked`, 4005 `hello_timeout`,
  4006 `too_many_connections` (the account has as many as it may; try again later); 1012
  on server restart.

## Alternatives considered

- **Protobuf/MessagePack/CBOR now:** not justified without measurements. JSON keeps
  debugging and third-party bots easy. Revisit if gateway CPU or bandwidth shows up in
  profiles.
- **gRPC:** poor fit for browser-adjacent and webview clients and simple bots.
- **SSE plus POST:** workable, but WebSocket is needed later for interactive and low-latency
  features anyway.

## Consequences

One serializer (serde_json) everywhere. The golden tests make accidental breaking changes
visible in review.
