//! Creating workspaces and channels, and setting roles, from the client (M1 slice 4).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelKind, Role};

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_new_workspace_and_channel_show_up_at_once_here_and_live_elsewhere(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    let online = |c: &yapp_client_core::ClientHandle| c.connection() == ConnectionState::Online;
    assert!(eventually(Duration::from_secs(5), || async { online(&bob) }).await);

    // Shown to the creator straight away, no waiting for a sync.
    let ws = alice.create_workspace("Board Games").await.unwrap();
    let mine = alice.workspaces().unwrap();
    let new = mine.iter().find(|w| w.id == ws).unwrap();
    assert_eq!(
        (new.role, new.channels[0].name.as_str()),
        (Role::Owner, "general")
    );

    // A channel in a shared workspace reaches bob's running client by itself.
    let shared = env.s.ws_a;
    let ch = alice
        .create_channel(shared, "Game Night", ChannelKind::Public)
        .await
        .unwrap();
    assert!(
        alice
            .workspaces()
            .unwrap()
            .iter()
            .any(|w| w.channels.iter().any(|c| c.id == ch))
    );
    let bob_sees = || async {
        bob.workspaces()
            .unwrap()
            .iter()
            .any(|w| w.channels.iter().any(|c| c.id == ch))
    };
    assert!(
        eventually(Duration::from_secs(5), bob_sees).await,
        "bob's channel list updates live"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn names_are_checked_here_first_and_server_refusals_are_specific(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    let ws = env.s.ws_a;
    assert!(matches!(
        alice.create_workspace("  ").await,
        Err(ClientError::InvalidName(_))
    ));
    assert!(matches!(
        alice.create_channel(ws, "what?", ChannelKind::Public).await,
        Err(ClientError::InvalidName(_))
    ));
    assert!(matches!(
        alice
            .create_channel(ws, "General", ChannelKind::Public)
            .await,
        Err(ClientError::NameTaken)
    ));
    assert!(matches!(
        bob.create_channel(ws, "mine", ChannelKind::Public).await,
        Err(ClientError::Forbidden)
    ));
    assert!(matches!(
        bob.create_channel(env.s.ws_b, "mine", ChannelKind::Public)
            .await,
        Err(ClientError::NotFound)
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_owner_promotes_a_member_who_then_sees_the_new_role(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    let ws = env.s.ws_a;
    alice.set_role(ws, env.s.bob, Role::Admin).await.unwrap();
    let members = bob.members(ws).await.unwrap();
    let roles: Vec<_> = members
        .iter()
        .map(|m| (m.user.username.as_str(), m.role))
        .collect();
    assert_eq!(roles, vec![("alice", Role::Owner), ("bob", Role::Admin)]);
    let bob_role = || async {
        bob.workspaces()
            .unwrap()
            .iter()
            .any(|w| w.id == ws && w.role == Role::Admin)
    };
    assert!(
        eventually(Duration::from_secs(5), bob_role).await,
        "bob's client learns it live"
    );
    bob.create_channel(ws, "admins-can", ChannelKind::Private)
        .await
        .unwrap();
}
