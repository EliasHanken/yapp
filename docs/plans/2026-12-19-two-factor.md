# Two-step sign-in (TOTP), 2026-12-19

The founder asked for two-step sign-in before strangers join ("its of security importance!"). On a public server, the accounts worth stealing are owners and moderators, and a second factor is the defence against a reused or phished password. The founder approved the libraries `qrcode` (draws the setup QR code) and `chacha20poly1305` (encrypts the secrets at rest) on 2026-12-19.

Three PRs: the protocol and this design, the server, then the app. The protocol is in `crates/protocol/src/two_factor.rs` and `http.rs` (`LoginRequest::code`, `LoginResponse::two_factor_turned_off`, `ErrorCode::{TwoFactorRequired, InvalidTwoFactor}`), behind the feature `two_factor.v1`.

## What a person sees

- **Settings › Account › Two-step sign-in.** While it's off, **Turn on** asks for the password. Then a QR code appears, with the setup key below it in groups of four ("Can't scan it? Type this key"). Next comes "Enter the 6-digit code your app shows". When the code is right, it's on: "On since 19 Dec". **Turn off** asks for the password and a current code.
- **Signing in to an account with it on.** After the password, the same screen asks "Enter the 6-digit code from your authenticator app", with **Verify**. Below that, a link reads "Lost your phone? Use a recovery code", which opens the existing recovery flow.
- **A recovery code** sets a new password, as before, and also turns two-step sign-in off, since the phone may be what was lost. The app then says "Two-step sign-in was turned off. Turn it on again in Settings › Account."
- **An app without `two_factor.v1`** can't sign in to an account with it on. The server's message is "this account uses two-step sign-in: update YAPP to sign in".

## Decisions

| Decision | Chosen | Why | Self-critique | Revisit when |
|---|---|---|---|---|
| Kind of second factor | TOTP (RFC 6238: SHA-1, 6 digits, 30 s), which every authenticator app reads | One small algorithm, no third party, and it works offline | Phishable: a fake sign-in page can relay a code in real time. Passkeys aren't, but they're far harder in a GPUI desktop app | Passkeys after the beta |
| When the code is asked for | Only after a correct password (`401 two_factor_required`). The session is made only when both are right | Asking for the code before checking the password would say which accounts have 2FA on. This way, someone who doesn't know the password learns nothing new | A right password is confirmed to whoever got this far. The same holds without 2FA, since that person would simply be signed in | — |
| Limits | The code travels in the same `POST /v1/sessions` as the password, so the existing per-address and per-(address, username) limiters and the growing delay apply. A wrong code counts as a failed sign-in; `two_factor_required` doesn't | Six digits is a million codes, and the limiters already cap tries at a handful per minute | — | — |
| Window and replay | Accept the step before, the current one, and the one after (±30 s). Keep the last step used and refuse any step at or below it | Clocks drift; replay protection stops a shoulder-surfed or relayed code from working twice | — | — |
| Secret at rest | 160 random bits, encrypted with XChaCha20-Poly1305 under a 32-byte server key, with the user id as associated data. The key is `<data_dir>/two-factor.key`, made `0600` at first start, or `--two-factor-key-file`. A database dump alone can't read the secrets | Unlike passwords, TOTP secrets can't be hashed: the server needs them to check codes | Losing the key file locks out every 2FA account, except through recovery codes or the operator. The ops playbook says to back up the key separately from the database | A key-rotation command, if one is ever needed |
| Turning it on | `setup` (password) keeps a pending secret, and `enable` (a code from it) turns it on. Another `setup` replaces a pending one. Turning it on doesn't sign out other sessions | Proving the authenticator holds the secret before it counts means nobody locks themselves out by a scan that failed | A stolen session plus the password could turn it on and lock the owner out. But that attacker can already change the password | — |
| Turning it off | Password and a current code; or a recovery code (which also resets the password); or the operator: `yapp-server admin two-factor-off <username>`, logged | A lost phone needs a way back, and the recovery codes from slice 4 are exactly that | — | — |
| Other actions | Delete account and export keep asking for the password only | They need a live session already. Adding the code is a small follow-up if wanted | — | After the beta |
| Setup secret in the app | Held only while the setup sheet is open; never logged; Debug is redacted; dropped on close | Same rule as recovery codes | — | — |

## Server (`apps/server`)

- **Migration** `0053_two_factor.sql`: a table `two_factor` with:
  - `user_id` (primary key, references users, `ON DELETE CASCADE`);
  - `secret_ct bytea` and `nonce bytea`;
  - `enabled_at timestamptz NULL` (`NULL` means pending);
  - `last_step bigint NULL`;
  - `created_at`.
- **`two_factor.rs`:**
  - TOTP built on the `hmac` and `sha1` crates already in the tree, tested against the RFC 6238 SHA-1 vectors;
  - the code compare in constant time;
  - encrypt and decrypt;
  - `status`, `setup`, `enable`, `disable`, and `check_login(user, code)`, which takes a row lock so two sign-ins can't both use one step.
- **Sign-in** (`auth::login`): after the password verifies, if 2FA is on, then:
  - no code gives `TwoFactorRequired`, which doesn't count against the backoff;
  - a wrong code gives `InvalidTwoFactor`, which counts as a failure;
  - a right code makes the session.
- **Recovery** (`recovery::recover`): deletes the row and sets `two_factor_turned_off` (shown only to `two_factor.v1` apps).
- **Admin:** `yapp-server admin two-factor-off <username>`, written to the server log by user id.
- **Threat model:** a new row for two-step sign-in, and the account-takeover row (T53) updated.

## App (`crates/client-core`, `apps/desktop-gpui`, `apps/cli`)

- **client-core:**
  - `login(username, password, code: Option<&str>)`;
  - `ClientError::TwoFactorRequired`, with the invalid-code case as a refusal with words;
  - `two_factor_status`, `two_factor_setup(password)`, `two_factor_enable(code)`, `two_factor_disable(password, code)`;
  - all sent only to a server that lists `two_factor.v1`.
- **Sign-in screen:** the code step as above. Digits only; spaces are ignored; it submits on the sixth digit or on Enter.
- **Settings › Account:**
  - the Two-step sign-in section, with the QR code drawn from `qrcode`'s modules as GPUI squares (no image crate), on a white quiet zone so phones can read it in dark mode;
  - the setup key in groups of four, selectable.
- **CLI:** `YAPP_CODE` for an account with it on, and the exhaustive event match kept.
