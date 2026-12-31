//! Two-step sign-in in the app's core (`two_factor.v1`,
//! docs/plans/2026-12-19-two-factor.md), against the real server: turning it on with a
//! code from the new secret, signing in with the code after the password, the words for
//! a wrong code, turning it off, and a recovery code turning it off and saying so.
//! Codes are made here as an authenticator app makes them (RFC 6238, with `ring`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::PgPool;
use support::{Env, PW, eventually};
use yapp_client_core::two_factor::WRONG_CODE;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};

const NEW_PW: &str = "a brand new long password";

/// A base32 secret (RFC 4648, no padding) as bytes.
fn base32(secret: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut bits, mut held, mut out) = (0u32, 0u32, Vec::new());
    for c in secret.bytes() {
        let v = ALPHABET.iter().position(|&a| a == c).expect("base32") as u32;
        held = (held << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    out
}

/// The 6-digit code for time step `step` (30 s each since 1970).
fn totp(key: &[u8], step: u64) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key);
    let tag = ring::hmac::sign(&key, &step.to_be_bytes());
    let h = tag.as_ref();
    let at = usize::from(h[19] & 0x0f);
    let n = u32::from_be_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]]) & 0x7fff_ffff;
    format!("{:06}", n % 1_000_000)
}

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The code for the step `offset` steps from now: each use must be a later step than
/// the last one (the server refuses a step used already), within a step either side.
fn code(key: &[u8], offset: i64) -> String {
    totp(key, (now_s() / 30).checked_add_signed(offset).unwrap())
}

/// Not in the last seconds of a step, so a code for the step before is still taken
/// when it arrives.
async fn early_in_a_step() {
    let into = now_s() % 30;
    if into >= 26 {
        tokio::time::sleep(Duration::from_secs(31 - into)).await;
    }
}

async fn online(c: &ClientHandle) {
    assert!(
        eventually(support::PATIENCE, || async {
            c.connection() == ConnectionState::Online
        })
        .await
    );
}

/// Turn two-step sign-in on for `c` (whose password is `PW`): the key its
/// authenticator app now holds. Uses the step before now.
async fn turn_on(c: &ClientHandle) -> Vec<u8> {
    online(c).await;
    assert!(c.server_has_two_factor());
    let setup = c.two_factor_setup(PW).await.unwrap();
    let key = base32(&setup.secret);
    early_in_a_step().await;
    c.two_factor_enable(&code(&key, -1)).await.unwrap();
    key
}

#[test]
fn the_codes_made_here_are_an_authenticator_apps() {
    // RFC 6238 appendix B, SHA-1, T = 59 s: 94287082, of which an app shows six digits.
    assert_eq!(totp(b"12345678901234567890", 59 / 30), "287082");
    assert_eq!(base32("GEZDGNBV"), b"12345");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_in_asks_for_the_code_after_the_password(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let key = turn_on(&alice).await;
    let laptop = || env.config(env.origin(), "alice-laptop");

    // A wrong password says nothing about two-step sign-in.
    let e = ClientHandle::login(laptop(), "alice", "wrong password", None)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, ClientError::InvalidCredentials), "{e:?}");

    // The right one: now the code.
    let e = ClientHandle::login(laptop(), "alice", PW, None)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, ClientError::TwoFactorRequired), "{e:?}");

    // A wrong code, in plain words.
    let e = ClientHandle::login(laptop(), "alice", PW, Some(&code(&key, 5)))
        .await
        .err()
        .unwrap();
    assert!(
        matches!(&e, ClientError::Refused(m) if m == WRONG_CODE),
        "{e:?}"
    );
    assert_eq!(
        e.to_string(),
        "That code didn't work. Codes change every 30 seconds; try the current one."
    );

    // The right one, typed as an app shows it: signed in.
    let right = code(&key, 0);
    let typed = format!("{} {}", &right[..3], &right[3..]);
    let signed_in = ClientHandle::login(laptop(), "alice", PW, Some(&typed))
        .await
        .unwrap();
    assert_eq!(signed_in.user().username, "alice");
    assert!(!signed_in.take_two_factor_turned_off());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn turning_it_on_and_off_takes_the_password_and_a_code(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert_eq!(alice.two_factor_status().await.unwrap(), None);

    let e = alice.two_factor_setup("wrong password").await.unwrap_err();
    assert!(matches!(e, ClientError::WrongPassword), "{e:?}");
    let setup = alice.two_factor_setup(PW).await.unwrap();
    let printed = format!("{setup:?}");
    assert!(!printed.contains(&setup.secret) && !printed.contains("otpauth"));
    assert!(setup.uri.starts_with("otpauth://totp/"));
    let key = base32(&setup.secret);

    // A code that isn't from the new secret doesn't turn it on.
    let e = alice.two_factor_enable(&code(&key, 5)).await.unwrap_err();
    assert!(
        matches!(&e, ClientError::Refused(m) if m == WRONG_CODE),
        "{e:?}"
    );
    assert_eq!(alice.two_factor_status().await.unwrap(), None);

    early_in_a_step().await;
    alice.two_factor_enable(&code(&key, -1)).await.unwrap();
    let since = alice.two_factor_status().await.unwrap().expect("on");
    assert!((time::OffsetDateTime::now_utc() - since).whole_minutes() < 5);

    // Off takes the password and a current code.
    let e = alice
        .two_factor_disable("wrong password", &code(&key, 0))
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::WrongPassword), "{e:?}");
    let e = alice
        .two_factor_disable(PW, &code(&key, 5))
        .await
        .unwrap_err();
    assert!(
        matches!(&e, ClientError::Refused(m) if m == WRONG_CODE),
        "{e:?}"
    );
    alice.two_factor_disable(PW, &code(&key, 1)).await.unwrap();
    assert_eq!(alice.two_factor_status().await.unwrap(), None);

    // And signing in no longer asks.
    ClientHandle::login(env.config(env.origin(), "alice-laptop"), "alice", PW, None)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_recovery_code_turns_it_off_and_says_so(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let codes = alice.new_recovery_codes(PW).await.unwrap();
    alice.confirm_recovery_codes(codes.batch()).await.unwrap();
    let recovery_code = codes.shown()[0].clone();
    drop(codes);
    turn_on(&alice).await;

    let phone = ClientHandle::recover(
        env.config(env.origin(), "alice-phone"),
        "alice",
        &recovery_code,
        NEW_PW,
    )
    .await
    .unwrap();
    assert!(phone.take_two_factor_turned_off(), "said once");
    assert!(!phone.take_two_factor_turned_off());
    assert_eq!(phone.take_bots_and_webhooks_ended(), 0, "they made none");
    online(&phone).await;
    assert_eq!(phone.two_factor_status().await.unwrap(), None);

    // The new password alone signs in now.
    ClientHandle::login(
        env.config(env.origin(), "alice-laptop"),
        "alice",
        NEW_PW,
        None,
    )
    .await
    .unwrap();
}
