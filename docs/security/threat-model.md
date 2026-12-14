# Threat model

Status: **M0, revised at the end of M0 against what was built (2026-12-13).** This covers
the M0 technical proof only. It is revised at
every milestone that adds a trust boundary (attachments, voice, extensions, connectors,
AI, games). Nothing in M0 is suitable for public exposure.

## Scope and assets

| Asset | Where | Notes |
|---|---|---|
| Message content | Postgres, client SQLite cache, in transit | Primary confidentiality asset |
| Workspace/channel membership | Postgres | Determines every authorization decision |
| Passwords | Postgres (Argon2id hash) | Local test accounts only in M0 |
| Session tokens | Server (SHA-256 hash only); desktop: OS keychain; CLI: user-only file | Bearer credentials |
| Load-test tokens | `yapp-server seed --profile load --emit-tokens FILE` (0600), throwaway database | Valid only against the throwaway load database; `scripts/bench-server.sh` keeps them in a 0700 temp directory and deletes it on exit |
| Availability of chat | Server process | A misbehaving client must not degrade others |

## Trust boundaries

1. Desktop client ↔ server (network). The client is **untrusted**: all UI gating is
   cosmetic, and the server re-checks everything.
2. Server ↔ PostgreSQL (local network / container).
3. Client process ↔ local disk (SQLite cache readable by the OS user).
4. *(Retired 2026-12-13 with the Tauri prototype.)* Rust shell ↔ webview JavaScript.

## Threats and M0 mitigations

| # | Threat | M0 mitigation | Test |
|---|---|---|---|
| T1 | Cross-tenant read: user reads, pages, searches or subscribes to a channel in a workspace they don't belong to | Every repository query takes `(user_id, channel_id)` and joins membership; gateway resume/subscribe filters by the same check; unknown or forbidden returns 404 | Integration tests: non-member gets 404 on history, post and resume; resume never includes foreign channels |
| T2 | Cross-tenant write / impersonation: posting as another user or into a foreign channel | Author always comes from the authenticated session, never the request body; channel authz checked inside the write transaction | Integration test: body-supplied author is ignored or rejected; foreign channel post returns 404 |
| T3 | Session theft or replay | 256-bit random tokens; only SHA-256 stored server-side; expiry; token sent in `Authorization` header or first gateway frame, never in URLs or logs | Unit test that tokens are absent from logs (tracing redaction); expiry test |
| T4 | Password guessing; account lockout by others | Argon2id (m=19456 KiB, t=2, p=1); login limits per client (30/min) and per (client, username) (10/min), where a client is an IPv4 address or an IPv6 /64. No key depends on the username alone, so others cannot lock an account out. Since M1, a per-account delay after 5 attempts without a success (1 s, doubling, capped at 5 min; reset by a success or an hour without attempts) slows distributed guessing. Attempts count when they start, so parallel requests cannot share one opening. The delay never applies to a client that signed in to that account in the last 30 days (recorded per session in the database), so others cannot lock the owner out of their usual networks. Signing a device out from another one, or changing the password, ends that trust for every network but the one that did it. Real accounts are tracked exactly, by id, and nothing done with made-up names touches them. Made-up names get the same delay, so it does not reveal which accounts exist, in a fixed number of slots chosen by a per-process keyed hash: memory never grows, and a flood can only add delay to colliding names, never lift one. **Residual risk:** the delay counters are in memory (a restart resets them); someone sharing the owner's network is not delayed beyond the per-client limits; and an owner signing in from a network they never used before can be kept waiting up to 5 min per attempt by a determined attacker; and during a flood big enough to fill most made-up-name slots (hundreds of thousands of attempts within an hour), a made-up name may be delayed sooner than a real one, a hint at which names exist. Usernames are not secret in YAPP (workspace members see them), so this is preferred to letting made-up names delay real accounts | `login_rate_limit_per_ip_and_username`, `login_limit_keys_never_lock_a_username_globally`, `failed_logins_slow_down_per_account`, `a_network_that_signed_in_before_is_not_slowed_by_failed_logins`, `login_attempts_add_a_growing_capped_delay_until_a_success`, `guessing_made_up_names_never_delays_a_real_account`, `made_up_names_are_delayed_like_real_ones_whatever_their_spelling`, `signing_out_a_device_or_changing_the_password_ends_that_networks_trust`, `a_device_signed_out_remotely_is_no_longer_trusted` |
| T5 | Duplicate or reordered messages corrupting history (integrity) | Idempotency key `(author, client_message_id)` unique; per-channel seq assigned under row lock | Concurrency and retry tests ([ADR-0004](../adr/0004-sync-and-ordering.md)) |
| T6 | Resource exhaustion by one client (huge messages, flooding, slow reads) | Body ≤ 4000 Unicode scalar values and ≤ 16 KiB; request body limit; bounded per-connection queues, with slow consumers disconnected; every gateway write is time-bounded (10 s) and a kill interrupts a blocked write, so a client that stops reading cannot pin a task or socket; replay cap; per-user send rate limit (20/10 s across all sessions) | Gateway tests `slow_consumer_is_disconnected_without_blocking_others`, `blocked_non_reading_client_is_dropped`; oversize tests. Under load (`docs/benchmarks/m0-server.md`): 10 non-reading sessions during 1000-connection traffic moved others' p95 by +0.5 %. At that rate the queue did not overflow, so eviction under load is still unmeasured |
| T7 | Accidental public exposure of dev server | Loopback bind by default; non-loopback without TLS is refused unless `--insecure-dev-allow-nonlocal` is passed, and that prints a warning | Startup test |
| T8 | Local cache disclosure (another OS user, backups) | Cache is in the per-user app data directory with user-only permissions. **Not encrypted at rest in M0** (known limitation) | Permission check on Unix |
| T9 | Account mixing in a shared client (multi-instance) | Cache database is keyed by `(instance origin, user id)`; separate files; logout deletes that file and the saved token; cache and `session.token` are created `0600` in `0700` directories (Unix) | client-core tests `cache_path_is_per_origin_and_user`, `logout_deletes_cache` |
| T11 | Attachments (M1): a malicious file run or rendered as a page, a file reaching people outside the channel, storage exhaustion, a decompression bomb crashing clients | The server decides the type from the bytes, never the name; only PNG, JPEG, GIF and WebP within limits (≤ 8192 px a side; ≤ 40 MP decoded across all frames, counted from the GIF, APNG or WebP container without decoding, so a tiny file describing thousands of frames is not previewed; a frame reaching outside the canvas makes the file not previewable, so the canvas bounds every frame; animated ≤ 10 MiB) are marked as images and served inline; everything else is `application/octet-stream` with `Content-Disposition: attachment`. Every download sends `nosniff` and `Content-Security-Policy: sandbox; default-src 'none'`. Downloads check read access to the file's channel, and an unsent upload is visible only to its uploader; unknown or forbidden is 404. A post attaches only the poster's own unsent uploads to that channel, atomically. Uploads stream to a staging file with a hard size limit (25 MiB default) and pass a screen hook before being stored. They have their own timeout (10 min), and a client that sends nothing for 30 s is cut off. A staging file is removed however the upload ends, including when the client hangs up, and any left by a crash are swept at start and hourly; uploads share the per-user send rate limit; unsent uploads are swept after 24 h; deleting a message deletes its files. File names lose directories, control and bidi-override characters. The desktop opens only server-verified images with the system viewer, and offers other files only as "Save…". **Residual risk:** the desktop trusts its server's image verdict (a hostile server could send a bomb to its own users); no malware scanning (the screen hook is where it plugs in); no per-user or per-workspace storage quota, so a member can fill the disk at the rate limit; a removed member keeps any files they already downloaded; files stay on disk if a channel row is ever deleted outside the app | `tests/attachments.rs` (server and client-core): `anything_but_a_real_image_downloads_as_a_file`, `only_people_who_can_read_the_channel_get_its_files`, `an_upload_goes_once_into_its_own_channel_by_its_uploader`, `too_big_uploads_are_refused_and_not_kept`, `deleting_a_message_deletes_its_files`, `uploads_never_sent_are_swept_after_a_day`, `animations_too_big_to_decode_download_as_files`; storage `an_upload_abandoned_midway_leaves_no_staging_file`, `a_client_that_stops_sending_is_cut_off`, `stale_staging_files_are_swept`; `frames::tests`; domain `file_names_lose_paths_and_control_characters` |
| T12 | Profiles (M1 slice 7b): a profile, picture or banner seen by people who share nothing with its owner; a hostile image as a picture; a bio used to spoof other text | A profile and its images are visible only to the owner and people who share a workspace or a conversation with them (unknown or forbidden is 404). Pictures and banners pass the attachment screen (T11) and must be PNG, JPEG, GIF or WebP within the decode budget, ≤ 8 MiB, under the shared upload rate limit. They are served with the same headers as attachments. Replacing or removing one deletes the old row and bytes. Bios are ≤ 300 characters on ≤ 8 lines, with no control or bidi-override characters. Name and picture changes go live only to people who can see the profile. **Residual risk:** someone who stops sharing a workspace keeps any picture they already downloaded | `tests/profiles.rs` (server and client-core): `people_who_share_a_workspace_see_your_name_and_bio`, `pictures_must_be_images_and_old_ones_are_deleted`, `a_picture_shows_on_your_messages_and_to_people_who_see_you`; gateway `a_profile_change_reaches_people_who_share_something_and_no_one_else`; domain `bios_are_short_trimmed_and_may_be_empty` |
| T14 | Presence (M1 slice 7b): someone who shares nothing with a person learns when they are online; an invisible person shown as online; presence used to flood clients | A status reaches only people who share a workspace or conversation with the person (the profile audience), looked up again when they disconnect so someone removed meanwhile is not told. Invisible is decided on the server: others get `offline`. Each change of the chosen status has a counter, and the hub keeps the newer of what a connecting device read and what was chosen meanwhile, so a race cannot show an invisible person as online. Idle is reported per device (session) over HTTP, counts only while that device is connected, starts over at each connection, and never overrides a chosen status, so it can show no more than Online would. Changes are rate limited per user; presence frames go only to clients that ask for `presence.v1`, through the same bounded queues as messages. Residual: a person who reconnects often shows as briefly offline to others (no debounce yet), and the exact times someone connects, and when they step away from their computer (idle after 10 minutes), are visible to people who share something with them unless they choose invisible or do not disturb | `apps/server/tests/presence.rs` (audience, second device, invisible, stored choice, an older choice never wins, opt-in, idle per device, a choice beats idle, a reconnect starts active) |
| T10 | Webview injection (Tauri) | Message text rendered as text nodes, never HTML; strict CSP; minimal IPC allowlist; no remote content loaded | Fixture with HTML/script payloads renders inert |
| T11 | Supply chain | Locked dependencies; licence and advisory check (`cargo deny`) before adoption; provenance check for republished crates: `gpui-pre` and `gpui-component` were **rejected** (published by an individual account, not tied to Zed commits); JS: `pnpm-lock.yaml` with `--frozen-lockfile` | `cargo deny check` in the local check script. JS licences reviewed by hand (`pnpm licenses list`); no JS advisory scan yet |
| T12 | Tauri IPC abuse from a compromised webview | Capabilities grant only the app's own commands and event listening (no fs, shell, http, opener); every argument parsed and bounded (UUIDs, ≤ 512 rows, `MessageBody::parse`, allowlisted mark names, sanitised bench reports); the token never crosses IPC | `yapp-tauri` unit tests (bench report sanitising); CSP and capability check by probe build |
| T13 | Personal data in committed evidence | `yapp-bench` reports record repo-relative or `~/` paths; the xplat scripts scrub logs of home path, user name and host name; the desktop bench environment file drops the home path; raw load results contain no tokens | `report_paths_never_carry_the_home_directory`; grep of raw files before commit (manual) |

## Known M0 limitations (accepted)

- Plain HTTP and WS on loopback; TLS arrives with deployment work in M1. Until then the
  client core refuses any origin that is not `http://` on a loopback address, so a bearer
  token never crosses a network in cleartext. It also ignores proxy environment variables
  and does not follow redirects.
- Local cache is unencrypted at rest. The desktop app keeps the session token in the OS
  keychain (macOS verified; Windows and Linux backends built but not yet run); the CLI
  keeps it in a user-only file.
- The password field is masked, never copied, and the IME is given bullets, but GPUI
  has no secure-input mode (macOS `EnableSecureEventInput`), so other processes with
  input-monitoring permission could read keystrokes while it is focused.
- No membership revocation flow (no admin API yet), so revocation-while-connected is
  untested. M1 must add revoke → disconnect or unsubscribe → cache purge, with tests.
- No moderation, reporting, blocking or audit log.
- Load testing is loopback-only: `yapp-load` refuses non-loopback servers, because tokens
  would travel without TLS. **TLS needs a founder sign-off on approach before any
  non-loopback test or deployment** (M1).
- Gateway resume can deliver the same seq twice on one socket (registration happens before
  replay, by design). Clients must dedupe by seq; client-core does (`INSERT OR IGNORE`).
  Observed in load tests, with no double commits.
- No JavaScript advisory scan (`pnpm audit` contacts a registry; not run). Dev-only JS
  tools carry BlueOak-1.0.0 and Python-2.0 licences, which are outside the ADR-0001
  allowlist: founder decision pending.
- No adversarial testing has been performed. No security claims are made.

## Out of scope until their milestone

Attachments and malware (M1), media and TURN abuse (M2), extensions and webhooks (M3),
connectors and SSRF (M8), AI and MCP prompt injection and tool poisoning (M9), game
runtime isolation (M6), E2EE and federation (separate specs).
