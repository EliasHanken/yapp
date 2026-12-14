# ADR-0006: M0 authentication and sessions

- Status: proposed
- Date: 2026-12-13

## Context

M0 may use local test accounts only, but must not build habits we'd have to unlearn:
proper password hashing, opaque revocable sessions, and no tokens in URLs or logs. Full
account lifecycle (signup, reset, MFA, device management) is M1+.

## Decision

- **Accounts:** created only by `yapp-server seed` (dev) or `yapp-server admin
  create-user`. There is no public signup in M0. Passwords are hashed with **Argon2id**
  (`argon2` crate) with **explicitly set** parameters m=19456 KiB, t=2, p=1 (the OWASP
  minimum) rather than relying on crate defaults, and a per-hash random salt. Hashes use
  the PHC string format, so parameters can be raised later and old hashes re-hashed on
  login.
- **Login:** `POST /v1/sessions {username, password}` returns `{token, expires_at, user}`.
  It runs constant-time verification and returns the same error for an unknown user or a
  wrong password. Rate limits: 30 attempts per minute per source IP, and 10 per minute per (IP, username) pair. Never per username alone, which would let anyone lock an account out.
- **Tokens:** 32 random bytes from the OS CSPRNG, base64url, prefixed `yapp_s_`. The server
  stores only `sha256(token)` plus `(user_id, created_at, expires_at, revoked_at)`.
  Lifetime is 7 days in M0. Rotation and refresh tokens arrive in M1.
- **Transport:** HTTP uses `Authorization: Bearer <token>`. The gateway uses the token in
  the first `hello` frame, never in the URL. The gateway must receive `hello` within 5 s.
- **Logout:** `DELETE /v1/sessions/current` sets `revoked_at`. Open gateways for that
  session are closed.
- **Own sessions (M1, 2026-12-13):** `GET /v1/sessions` lists the caller's live sessions
  with a `label` (the login's User-Agent, control characters dropped, at most 80 characters)
  and marks the current one. `DELETE /v1/sessions/{id}` revokes one of the caller's own
  sessions and closes its gateways; any other id, including another user's, is 404.
- **Accounts by invite (M1, 2026-12-13):** no open signup. Instance admins
  (`users.instance_admin`; set with `yapp-server admin set-admin` or
  `create-user --admin`) create invites with `POST /v1/invites` (1 to 100 uses, 1 to 720
  hours, optionally joining a workspace), list usable ones and revoke them. Codes are
  `yapp_i_` plus 256 random bits, stored only as SHA-256 hashes, shown once; links are
  `<origin>/i/<code>`. `POST /v1/accounts {invite, username, display_name, password}`
  creates the account and signs it in. Claiming the invite, creating the user, joining
  the workspace and creating the session commit in one transaction, so a taken
  username (409 `username_taken`) leaves the invite unused. Unknown, revoked, used-up
  and expired codes all get 400 `invalid_invite`. A bad code is rejected before any
  password hashing, and attempts are limited per client address.
- **Password change (M1):** `POST /v1/account/password {current_password, new_password}`.
  The new password must be 8 to 256 characters (`yapp_domain::NewPassword`). A wrong
  current password is 403 `wrong_password`, so clients don't mistake it for an expired
  session. Attempts are limited per user (10 per minute, the login limiter's per-key rate),
  so a stolen session is not an unlimited password oracle. On success every other session
  of the user is revoked and its gateways are closed with 4004; the calling session stays.
- **Network exposure:** the server binds `127.0.0.1:7171` by default. A non-loopback bind
  without TLS fails at startup unless `--insecure-dev-allow-nonlocal` is passed, which
  logs a prominent warning. This is how the founder's own LAN machines can test against
  the Mac. TLS termination arrives in M1. *Update, M1 slice 10:* the server serves TLS
  itself (`--tls-cert`/`--tls-key`, rustls on `ring`) and a non-loopback bind needs it;
  clients verify with `rustls-platform-verifier` and accept `https://` origins (threat
  model T17).
- **Client token storage:** in M0, a file next to the cache with user-only permissions.
  From M1 the desktop app keeps it in the OS credential store (macOS Keychain, Windows
  Credential Manager, Linux Secret Service, via `keyring-core` and its native store
  crates), one entry per server origin. The CLI, tests, and desktop builds run with
  `YAPP_TOKEN_STORE=file` keep the file. Without a usable keychain the desktop app
  falls back to the file and says so on stderr.

## Alternatives considered

- **JWT access tokens:** stateless, but revocation needs a denylist anyway. Opaque tokens
  with a hashed lookup are simpler and revocable.
- **OAuth/OIDC now:** the right path for hosted SSO later, but it isn't needed to prove
  sync.

## Consequences

Every authenticated request costs one indexed lookup on the token hash. That is
acceptable; a short-TTL in-memory cache can be added if measurements demand it.
