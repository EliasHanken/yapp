//! Creating accounts with invites, and managing invites as an instance admin.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, NewAccount};

const NEW_PW: &str = "dana's long password";

async fn make_admin(env: &Env, username: &str) {
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = $1")
        .bind(username)
        .execute(&env.pool)
        .await
        .unwrap();
}

/// Registering must fail; the error.
async fn refused(config: yapp_client_core::ClientConfig, account: NewAccount<'_>) -> ClientError {
    match ClientHandle::register(config, account).await {
        Ok(_) => panic!("registration should have been refused"),
        Err(e) => e,
    }
}

fn dana(invite: &str) -> NewAccount<'_> {
    NewAccount {
        invite,
        username: "dana",
        display_name: "Dana Doe",
        password: NEW_PW,
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_admin_invites_someone_who_registers_and_lands_in_the_workspace(pool: PgPool) {
    let env = Env::new(pool).await;
    make_admin(&env, "alice").await;
    let alice = env.client("alice").await;
    assert!(alice.account().await.unwrap().instance_admin);

    let created = alice.create_invite(Some(env.s.ws_a), 1, 24).await.unwrap();
    assert!(
        created.link.starts_with(&format!(
            "{}/i/yapp_i_",
            env.origin().as_str().trim_end_matches('/')
        )),
        "the link names this server"
    );
    assert_eq!(alice.invites().await.unwrap().len(), 1);

    let config = env.config(env.origin(), "dana");
    let dana = ClientHandle::register(config, dana(&created.link))
        .await
        .unwrap()
        .client;
    assert_eq!(dana.user().username, "dana");
    assert!(
        eventually(support::PATIENCE, || async {
            dana.connection() == ConnectionState::Online
        })
        .await
    );
    let workspaces = dana.workspaces().unwrap();
    assert_eq!(workspaces.len(), 1, "joined the invite's workspace");
    assert!(!dana.account().await.unwrap().instance_admin);
    assert!(
        alice.invites().await.unwrap().is_empty(),
        "single use: now used"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn registration_problems_come_back_as_specific_errors(pool: PgPool) {
    let env = Env::new(pool).await;
    make_admin(&env, "alice").await;
    let alice = env.client("alice").await;
    let created = alice.create_invite(None, 1, 24).await.unwrap();
    let config = || env.config(env.origin(), "dana");

    let weak = NewAccount {
        password: "short",
        ..dana(&created.link)
    };
    let e = refused(config(), weak).await;
    assert!(matches!(e, ClientError::InvalidPassword(_)), "{e:?}");
    let bad_name = NewAccount {
        username: "no spaces",
        ..dana(&created.link)
    };
    let e = refused(config(), bad_name).await;
    assert!(matches!(e, ClientError::InvalidAccount(_)), "{e:?}");
    let taken = NewAccount {
        username: "bob",
        ..dana(&created.link)
    };
    let e = refused(config(), taken).await;
    assert!(matches!(e, ClientError::UsernameTaken), "{e:?}");
    let e = refused(config(), dana("yapp_i_not-real")).await;
    assert!(matches!(e, ClientError::InvalidInvite), "{e:?}");
    let e = refused(config(), dana("hello")).await;
    assert!(
        matches!(e, ClientError::NotAnInvite),
        "not a link or code: {e:?}"
    );
    let e = refused(config(), dana("  ")).await;
    assert!(matches!(e, ClientError::NotAnInvite), "empty: {e:?}");

    // None of that used up the invite.
    ClientHandle::register(config(), dana(&created.link))
        .await
        .unwrap();
}

/// As the server says it, which the app shows as a sentence: what to do stands there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_full_server_says_so_in_plain_words(pool: PgPool) {
    let full = yapp_server::app::Config {
        most_accounts: 1,
        ..support::server_config()
    };
    let env = Env::with_config(pool, full).await;
    make_admin(&env, "alice").await;
    let alice = env.client("alice").await;
    let created = alice.create_invite(None, 1, 24).await.unwrap();
    let e = refused(env.config(env.origin(), "dana"), dana(&created.link)).await;
    let ClientError::Refused(said) = &e else {
        panic!("{e:?}")
    };
    assert!(said.starts_with("this server is full"), "{said}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn invites_are_for_admins_and_can_be_revoked(pool: PgPool) {
    let env = Env::new(pool).await;
    make_admin(&env, "alice").await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    let e = bob.create_invite(None, 1, 24).await.unwrap_err();
    assert!(matches!(e, ClientError::Forbidden), "{e:?}");

    let created = alice.create_invite(None, 5, 24).await.unwrap();
    alice.revoke_invite(created.invite.id).await.unwrap();
    assert!(alice.invites().await.unwrap().is_empty());
    let e = refused(env.config(env.origin(), "dana"), dana(&created.link)).await;
    assert!(matches!(e, ClientError::InvalidInvite), "{e:?}");
}
