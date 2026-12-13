# Threat model

Status: **M0 initial draft.** This covers the M0 technical proof only. It is revised at
every milestone that adds a trust boundary (attachments, voice, extensions, connectors,
AI, games). Nothing in M0 is suitable for public exposure.

## Scope and assets

| Asset | Where | Notes |
|---|---|---|
| Message content | Postgres, client SQLite cache, in transit | Primary confidentiality asset |
| Workspace/channel membership | Postgres | Determines every authorization decision |
| Passwords | Postgres (Argon2id hash) | Local test accounts only in M0 |
| Session tokens | Server (SHA-256 hash only), client OS keychain (M1) / dev file (M0) | Bearer credentials |
| Availability of chat | Server process | A misbehaving client must not degrade others |

## Trust boundaries

1. Desktop client ↔ server (network). The client is **untrusted**: all UI gating is
   cosmetic, and the server re-checks everything.
2. Server ↔ PostgreSQL (local network / container).
3. Client process ↔ local disk (SQLite cache readable by the OS user).
4. Tauri prototype only: Rust shell ↔ webview JavaScript (IPC command surface).

## Threats and M0 mitigations

| # | Threat | M0 mitigation | Test |
|---|---|---|---|
| T1 | Cross-tenant read: user reads, pages, searches or subscribes to a channel in a workspace they don't belong to | Every repository query takes `(user_id, channel_id)` and joins membership; gateway resume/subscribe filters by the same check; unknown or forbidden returns 404 | Integration tests: non-member gets 404 on history, post and resume; resume never includes foreign channels |
| T2 | Cross-tenant write / impersonation: posting as another user or into a foreign channel | Author always comes from the authenticated session, never the request body; channel authz checked inside the write transaction | Integration test: body-supplied author is ignored or rejected; foreign channel post returns 404 |
| T3 | Session theft or replay | 256-bit random tokens; only SHA-256 stored server-side; expiry; token sent in `Authorization` header or first gateway frame, never in URLs or logs | Unit test that tokens are absent from logs (tracing redaction); expiry test |
| T4 | Password guessing; account lockout by others | Argon2id (m=19456 KiB, t=2, p=1); login limits per client (30/min) and per (client, username) (10/min), where a client is an IPv4 address or an IPv6 /64. No key depends on the username alone, so others cannot lock an account out. **Residual risk:** distributed guessing against one account from many IPs is bounded only by per-IP limits and Argon2 cost; progressive per-account delay is an M1 item | `login_rate_limit_per_ip_and_username`, `login_limit_keys_never_lock_a_username_globally` |
| T5 | Duplicate or reordered messages corrupting history (integrity) | Idempotency key `(author, client_message_id)` unique; per-channel seq assigned under row lock | Concurrency and retry tests ([ADR-0004](../adr/0004-sync-and-ordering.md)) |
| T6 | Resource exhaustion by one client (huge messages, flooding, slow reads) | Body ≤ 4000 Unicode scalar values and ≤ 16 KiB; request body limit; bounded per-connection queues, with slow consumers disconnected; every gateway write is time-bounded (10 s) and a kill interrupts a blocked write, so a client that stops reading cannot pin a task or socket; replay cap; per-user send rate limit (20/10 s across all sessions) | Gateway tests `slow_consumer_is_disconnected_without_blocking_others`, `blocked_non_reading_client_is_dropped`; oversize tests |
| T7 | Accidental public exposure of dev server | Loopback bind by default; non-loopback without TLS is refused unless `--insecure-dev-allow-nonlocal` is passed, and that prints a warning | Startup test |
| T8 | Local cache disclosure (another OS user, backups) | Cache is in the per-user app data directory with user-only permissions. **Not encrypted at rest in M0** (known limitation) | Permission check on Unix |
| T9 | Account mixing in a shared client (multi-instance) | Cache database is keyed by `(instance origin, user id)`; separate files; logout deletes that file and the saved token; cache and `session.token` are created `0600` in `0700` directories (Unix) | client-core tests `cache_path_is_per_origin_and_user`, `logout_deletes_cache` |
| T10 | Webview injection (Tauri) | Message text rendered as text nodes, never HTML; strict CSP; minimal IPC allowlist; no remote content loaded | Fixture with HTML/script payloads renders inert |
| T11 | Supply chain | Locked dependencies; licence and advisory check (`cargo deny`) before adoption; provenance check for republished crates such as `gpui-pre` | `cargo deny check` in the local check script |

## Known M0 limitations (accepted)

- Plain HTTP and WS on loopback; TLS arrives with deployment work in M1. Until then the
  client core refuses any origin that is not `http://` on a loopback address, so a bearer
  token never crosses a network in cleartext. It also ignores proxy environment variables
  and does not follow redirects.
- Local cache is unencrypted at rest; session token is in a dev file, not the OS keychain.
- No membership revocation flow (no admin API yet), so revocation-while-connected is
  untested. M1 must add revoke → disconnect or unsubscribe → cache purge, with tests.
- No moderation, reporting, blocking or audit log.
- No adversarial testing has been performed. No security claims are made.

## Out of scope until their milestone

Attachments and malware (M1), media and TURN abuse (M2), extensions and webhooks (M3),
connectors and SSRF (M8), AI and MCP prompt injection and tool poisoning (M9), game
runtime isolation (M6), E2EE and federation (separate specs).
