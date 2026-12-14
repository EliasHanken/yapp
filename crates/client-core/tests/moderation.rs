//! Moderation from the client (M1 slice 9): bans, the audit log, and blocking.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::ConnectionState;
use yapp_protocol::http::AuditAction;

const T: Duration = Duration::from_secs(5);

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_ban_takes_the_workspace_away_and_is_in_the_log(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let ws = env.s.ws_a;
    let in_ws = || async { bob.workspaces().unwrap().iter().any(|w| w.id == ws) };
    assert!(eventually(T, in_ws).await);

    alice.ban(ws, env.s.bob, "spam").await.unwrap();
    let gone = || async { !bob.workspaces().unwrap().iter().any(|w| w.id == ws) };
    assert!(eventually(T, gone).await, "live, on bob's device");
    let bans = alice.bans(ws).await.unwrap();
    assert_eq!(
        bans.iter().map(|b| b.user.id).collect::<Vec<_>>(),
        vec![env.s.bob]
    );
    let log = alice.audit_log(ws, None).await.unwrap();
    assert_eq!(log.entries[0].action, AuditAction::MemberBanned);
    alice.unban(ws, env.s.bob).await.unwrap();
    assert!(alice.bans(ws).await.unwrap().is_empty());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn blocks_are_known_at_once_and_after_signing_in_again(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let online = || async { alice.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await);
    assert!(!alice.is_blocked(env.s.bob));
    alice.block(env.s.bob).await.unwrap();
    assert!(alice.is_blocked(env.s.bob), "at once");
    alice.shutdown().await;

    let again = yapp_client_core::ClientHandle::login(
        env.config(env.origin(), "alice-2"),
        "alice",
        support::PW,
    )
    .await
    .unwrap();
    let known = || async { again.is_blocked(env.s.bob) };
    assert!(eventually(T, known).await, "fetched after connecting");
    again.unblock(env.s.bob).await.unwrap();
    assert!(!again.is_blocked(env.s.bob));
}
