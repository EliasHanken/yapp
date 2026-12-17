//! Recovery codes in the app's core (beta slice 4): handed over once at sign-up in a
//! value that can't be copied or printed, used to set a new password when it's
//! forgotten, and replaced with the password.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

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
    let codes = recovery_codes.shown().to_vec();
    assert_eq!(codes.len(), 10);
    for code in &codes {
        assert!(!printed.contains(code.as_str()), "{code} printed");
    }
    assert!(!format!("{recovery_codes:?}").contains("yapp_r_"));
    // As text to copy or save: one per line.
    assert_eq!(recovery_codes.as_text().lines().count(), 10);
    drop(recovery_codes);
    assert_eq!(
        client.account().await.unwrap().recovery_codes_left,
        Some(10)
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn forgot_password_signs_in_with_a_code(pool: PgPool) {
    let env = Env::new(pool).await;
    let SignedUp {
        client: before,
        recovery_codes,
    } = sign_up(&env).await;
    let code = recovery_codes.shown()[0].to_lowercase();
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
        eventually(Duration::from_secs(5), || async {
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
    let old = recovery_codes.shown().to_vec();
    let e = client
        .new_recovery_codes("not my password at all")
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::WrongPassword), "{e:?}");
    let fresh = client.new_recovery_codes(PW).await.unwrap();
    assert_eq!(fresh.shown().len(), 10);
    assert!(fresh.shown().iter().all(|c| !old.contains(c)));
}
