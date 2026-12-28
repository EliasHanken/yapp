//! Recovery codes in the app's core (beta slice 4): handed over once at sign-up in a
//! value that can't be copied or printed, used to set a new password when it's
//! forgotten, and replaced with the password. New codes work once confirmed as saved,
//! and an account whose sign-up codes weren't saved is remembered as such across restarts.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, NewAccount, SignedUp};

const PW: &str = "dana's long password";
const NEW_PW: &str = "a brand new long password";

async fn sign_up(env: &Env) -> SignedUp {
    let new = yapp_server::invites::NewInvite {
        workspace: Some(env.s.ws_a),
        creates_accounts: true,
        issued_as: yapp_server::invites::IssuedAs::Instance,
        landing: None,
        max_uses: Some(1),
        expires_in_hours: None,
    };
    let (code, _) = yapp_server::invites::create(&env.pool, None, &new)
        .await
        .unwrap();
    ClientHandle::register(
        env.config(env.origin(), "dana"),
        NewAccount {
            invite: &code,
            username: "dana",
            display_name: "Dana Doe",
            password: PW,
        },
    )
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn recovery_codes_are_shown_once_and_dropped(pool: PgPool) {
    let env = Env::new(pool).await;
    let signed_up = sign_up(&env).await;
    let printed = format!("{signed_up:?}");
    let SignedUp {
        client,
        recovery_codes,
    } = signed_up;
    let recovery_codes = recovery_codes.expect("codes for an app that shows them");
    let codes = recovery_codes.shown().to_vec();
    assert_eq!(codes.len(), 10);
    for code in &codes {
        assert!(!printed.contains(code.as_str()), "{code} printed");
    }
    assert!(!format!("{recovery_codes:?}").contains("yapp_r_"));
    // As text to copy or save: one per line.
    assert_eq!(recovery_codes.as_text().lines().count(), 10);
    let batch = recovery_codes.batch();
    drop(recovery_codes);
    assert_eq!(
        client.account().await.unwrap().recovery_codes_left,
        Some(0),
        "not until saved"
    );
    client.confirm_recovery_codes(batch).await.unwrap();
    assert_eq!(
        client.account().await.unwrap().recovery_codes_left,
        Some(10)
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn codes_not_yet_saved_are_remembered_across_restarts(pool: PgPool) {
    let env = Env::new(pool).await;
    let SignedUp {
        client,
        recovery_codes,
    } = sign_up(&env).await;
    assert!(recovery_codes.is_some());
    assert!(client.recovery_codes_unsaved());
    // Quit before "I saved them": the codes are gone with the app.
    drop(recovery_codes);
    client.shutdown().await;

    let restored = ClientHandle::restore(env.config(env.origin(), "dana"))
        .await
        .unwrap()
        .expect("restored");
    assert!(restored.recovery_codes_unsaved(), "still to make and save");
    let fresh = restored.new_recovery_codes(PW).await.unwrap();
    assert!(restored.recovery_codes_unsaved(), "not until confirmed");
    restored
        .confirm_recovery_codes(fresh.batch())
        .await
        .unwrap();
    assert!(!restored.recovery_codes_unsaved());
    assert_eq!(
        restored.account().await.unwrap().recovery_codes_left,
        Some(10)
    );
    restored.shutdown().await;

    let again = ClientHandle::restore(env.config(env.origin(), "dana"))
        .await
        .unwrap()
        .expect("restored");
    assert!(!again.recovery_codes_unsaved(), "saved, and remembered so");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn forgot_password_signs_in_with_a_code(pool: PgPool) {
    let env = Env::new(pool).await;
    let SignedUp {
        client: before,
        recovery_codes,
    } = sign_up(&env).await;
    let recovery_codes = recovery_codes.unwrap();
    let code = recovery_codes.shown()[0].to_lowercase();
    before
        .confirm_recovery_codes(recovery_codes.batch())
        .await
        .unwrap();
    drop(recovery_codes);

    let e = ClientHandle::recover(
        env.config(env.origin(), "dana"),
        "dana",
        "yapp_r_0000",
        NEW_PW,
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(e, ClientError::InvalidRecovery), "{e:?}");
    let e = ClientHandle::recover(env.config(env.origin(), "dana"), "dana", &code, "short")
        .await
        .err()
        .unwrap();
    assert!(matches!(e, ClientError::InvalidPassword(_)), "{e:?}");

    let after = ClientHandle::recover(env.config(env.origin(), "dana"), "dana", &code, NEW_PW)
        .await
        .unwrap();
    assert_eq!(after.user().username, "dana");
    assert!(
        eventually(support::PATIENCE, || async {
            after.connection() == ConnectionState::Online
                && before.connection() == ConnectionState::AuthExpired
        })
        .await,
        "signed in; the session from before is signed out"
    );
    assert_eq!(after.account().await.unwrap().recovery_codes_left, Some(9));
    let e = ClientHandle::recover(env.config(env.origin(), "dana"), "dana", &code, NEW_PW)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, ClientError::InvalidRecovery), "once: {e:?}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn new_recovery_codes_need_the_password(pool: PgPool) {
    let env = Env::new(pool).await;
    let SignedUp {
        client,
        recovery_codes,
    } = sign_up(&env).await;
    let recovery_codes = recovery_codes.unwrap();
    let old = recovery_codes.shown().to_vec();
    client
        .confirm_recovery_codes(recovery_codes.batch())
        .await
        .unwrap();
    let e = client
        .new_recovery_codes("not my password at all")
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::WrongPassword), "{e:?}");
    let fresh = client.new_recovery_codes(PW).await.unwrap();
    assert_eq!(fresh.shown().len(), 10);
    assert!(fresh.shown().iter().all(|c| !old.contains(c)));
    // A newer set replaces one still waiting: confirming the older one is too late.
    let newer = client.new_recovery_codes(PW).await.unwrap();
    let e = client
        .confirm_recovery_codes(fresh.batch())
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::RecoveryCodesExpired), "{e:?}");
    client.confirm_recovery_codes(newer.batch()).await.unwrap();
    let e = ClientHandle::recover(env.config(env.origin(), "dana"), "dana", &old[0], NEW_PW)
        .await
        .err()
        .unwrap();
    assert!(
        matches!(e, ClientError::InvalidRecovery),
        "old ones end: {e:?}"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_server_says_whether_codes_are_still_needed(pool: PgPool) {
    let env = Env::new(pool).await;
    let SignedUp {
        client,
        recovery_codes,
    } = sign_up(&env).await;
    drop(recovery_codes);
    // Signed out and in again: nothing saved here says the codes were never saved…
    client.logout().await.unwrap();
    let again = ClientHandle::login(env.config(env.origin(), "dana"), "dana", PW, None)
        .await
        .unwrap();
    assert!(!again.recovery_codes_unsaved());
    // …but the server does, and the hint learns it.
    assert_eq!(again.recovery_codes_needed().await, Some(true));
    assert!(again.recovery_codes_unsaved());

    // Saved from another device: not needed here any more.
    let other = ClientHandle::login(env.config(env.origin(), "dana-laptop"), "dana", PW, None)
        .await
        .unwrap();
    let fresh = other.new_recovery_codes(PW).await.unwrap();
    other.confirm_recovery_codes(fresh.batch()).await.unwrap();
    assert_eq!(again.recovery_codes_needed().await, Some(false));
    assert!(!again.recovery_codes_unsaved());
    again.shutdown().await;
    let restored = ClientHandle::restore(env.config(env.origin(), "dana"))
        .await
        .unwrap()
        .expect("restored");
    assert!(!restored.recovery_codes_unsaved(), "and it's remembered");

    // An account from before recovery codes has none: needed too.
    let alice = env.client("alice").await;
    assert_eq!(alice.recovery_codes_needed().await, Some(true));
}

#[cfg(unix)]
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_failed_local_save_doesnt_undo_a_confirm(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new(pool).await;
    let SignedUp {
        client,
        recovery_codes,
    } = sign_up(&env).await;
    let codes = recovery_codes.unwrap();
    let session = find_session_file(&env.dir.path().join("dana"));
    let dir = session.parent().unwrap().to_owned();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = client.confirm_recovery_codes(codes.batch()).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    result.expect("the server has them: confirmed, whatever happened here");
    assert!(!client.recovery_codes_unsaved());
    assert_eq!(client.recovery_codes_needed().await, Some(false));
}

#[cfg(unix)]
fn find_session_file(dir: &std::path::Path) -> std::path::PathBuf {
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.file_name().is_some_and(|n| n == "session.token") {
                return path;
            }
        }
    }
    panic!("no session.token under {}", dir.display());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_account_is_asked_about_codes_once_on_each_device(pool: PgPool) {
    // Founder 2026-12-18: an account with no codes is asked once, then only reminded
    // quietly in Settings.
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    assert_eq!(
        alice.recovery_codes_needed().await,
        Some(true),
        "made before codes"
    );
    assert!(!alice.recovery_codes_asked());
    alice.mark_recovery_codes_asked().await.unwrap();
    assert!(alice.recovery_codes_asked());
    // Remembered for this account on this device, from one run to the next…
    alice.shutdown().await;
    let again = ClientHandle::restore(env.config(env.origin(), "alice"))
        .await
        .unwrap()
        .expect("restored");
    assert!(again.recovery_codes_asked());
    // Another device hasn't asked.
    let laptop = ClientHandle::login(
        env.config(env.origin(), "alice-laptop"),
        "alice",
        support::PW,
        None,
    )
    .await
    .unwrap();
    assert!(!laptop.recovery_codes_asked());
    // Saving codes clears it: running out one day asks again.
    let codes = again.new_recovery_codes(support::PW).await.unwrap();
    again.confirm_recovery_codes(codes.batch()).await.unwrap();
    assert!(!again.recovery_codes_asked());
    // …and signing out forgets it, with everything else this device kept for the
    // account: a new sign-in is asked like a new device.
    laptop.mark_recovery_codes_asked().await.unwrap();
    laptop.logout().await.unwrap();
    let fresh = ClientHandle::login(
        env.config(env.origin(), "alice-laptop"),
        "alice",
        support::PW,
        None,
    )
    .await
    .unwrap();
    assert!(!fresh.recovery_codes_asked());
}

/// #847: whoever runs the server lets someone back in who has no codes.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_code_from_whoever_runs_the_server_is_told_once_and_leads_to_new_codes(pool: PgPool) {
    use yapp_server::recovery::by_operator;
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let _bob = env.client("bob").await;
    // Put off once, long ago.
    alice.mark_recovery_codes_asked().await.unwrap();
    assert_eq!(alice.take_recovery_code_made(), None);
    let name = yapp_domain::Username::parse("alice").unwrap();
    let made = by_operator::make(&env.pool, &name).await.ok().unwrap();

    // Connecting again brings it, once on this device and once on another.
    alice.shutdown().await;
    let config = || env.config(env.origin(), "alice");
    let told = async |client: &ClientHandle| {
        let told = std::sync::Mutex::new(None);
        eventually(support::PATIENCE, || async {
            let at = client.take_recovery_code_made();
            at.inspect(|at| *told.lock().unwrap() = Some(*at)).is_some()
        })
        .await;
        told.into_inner().unwrap()
    };
    let alice = ClientHandle::restore(config()).await.unwrap().unwrap();
    let at = told(&alice).await.expect("told");
    assert!(alice.recovery_codes_asked());
    alice.shutdown().await;
    let alice = ClientHandle::restore(config()).await.unwrap().unwrap();
    // Who's online is sent after it on connecting, so it came too.
    let sees_bob = eventually(support::PATIENCE, || async {
        alice.status_of(env.s.bob) == yapp_domain::Status::Online
    });
    assert!(sees_bob.await);
    assert_eq!(alice.take_recovery_code_made(), None, "once");

    let back = ClientHandle::recover(config(), "alice", &made.shown, NEW_PW)
        .await
        .unwrap();
    assert!(!back.recovery_codes_asked(), "asked for new codes again");
    assert_eq!(back.recovery_codes_needed().await, Some(true));
    let phone = ClientHandle::login(
        env.config(env.origin(), "alice-phone"),
        "alice",
        NEW_PW,
        None,
    )
    .await
    .unwrap();
    assert_eq!(told(&phone).await, Some(at), "another device");
}
