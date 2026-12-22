//! Beta slice 4 in the app's core: an owner makes a sign-up link where the server allows
//! it, and someone who signs up or joins with a link learns where to land.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use std::time::Duration;

use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, NewAccount, WorkspaceInvite};
use yapp_domain::WorkspaceId;

const NEW_PW: &str = "dana's long password";

/// Sign-up links on, and workspace A (alice's) allowed to make them.
async fn env(pool: PgPool) -> Env {
    let config = yapp_server::app::Config {
        workspace_sign_up: true,
        ..support::server_config()
    };
    let env = Env::with_config(pool, config).await;
    allow(&env, env.s.ws_a).await;
    env
}

async fn allow(env: &Env, ws: WorkspaceId) {
    assert!(
        yapp_server::invites::set_sign_up_allowed(&env.pool, ws, true)
            .await
            .unwrap()
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn only_the_owner_of_an_allowed_workspace_may_make_sign_up_links(pool: PgPool) {
    let env = env(pool).await;
    let (alice, bob, carol) = (
        env.client("alice").await,
        env.client("bob").await,
        env.client("carol").await,
    );
    assert!(alice.may_make_sign_up_links(env.s.ws_a).await.unwrap());
    assert!(
        !bob.may_make_sign_up_links(env.s.ws_a).await.unwrap(),
        "a member"
    );
    assert!(
        !carol.may_make_sign_up_links(env.s.ws_b).await.unwrap(),
        "B isn't allowed"
    );
    let e = carol
        .create_workspace_invite(env.s.ws_b, &WorkspaceInvite::sign_up_link(5, 24))
        .await
        .unwrap_err();
    assert!(
        matches!(&e, ClientError::Server(m) if m.starts_with("sign_up_off")),
        "{e:?}"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_newcomer_who_signs_up_lands_in_the_links_channel(pool: PgPool) {
    let env = env(pool).await;
    let welcome =
        yapp_server::testing::insert_channel(&env.pool, env.s.ws_a, "welcome", "public").await;
    let alice = env.client("alice").await;
    let link = alice
        .create_workspace_invite(
            env.s.ws_a,
            &WorkspaceInvite {
                landing: Some(welcome),
                ..WorkspaceInvite::sign_up_link(5, 24)
            },
        )
        .await
        .unwrap();
    assert!(link.invite.creates_accounts);
    assert_eq!(link.invite.landing_channel_id, Some(welcome));

    let dana = ClientHandle::register(
        env.config(env.origin(), "dana"),
        NewAccount {
            invite: &link.link,
            username: "dana",
            display_name: "Dana Doe",
            password: NEW_PW,
        },
    )
    .await
    .unwrap()
    .client;
    // Given only once the workspace list is held here, so the channel is too.
    let mut landing = None;
    assert!(
        eventually(Duration::from_secs(5), || {
            landing = landing.or_else(|| dana.take_landing());
            let got = landing.is_some();
            async move { got }
        })
        .await
    );
    assert_eq!(landing, Some(welcome));
    assert!(
        dana.workspaces()
            .unwrap()
            .iter()
            .flat_map(|w| &w.channels)
            .any(|c| c.id == welcome),
        "held here when given"
    );
    assert_eq!(dana.take_landing(), None, "once");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_with_a_link_says_where_to_land(pool: PgPool) {
    let env = env(pool).await;
    let (alice, carol) = (env.client("alice").await, env.client("carol").await);
    let link = alice
        .create_workspace_invite(
            env.s.ws_a,
            &WorkspaceInvite {
                landing: Some(env.s.a_general),
                ..WorkspaceInvite::join_link(5, 24)
            },
        )
        .await
        .unwrap();
    assert!(!link.invite.creates_accounts);
    let joined = carol.join_workspace(&link.link).await.unwrap();
    assert_eq!(joined.workspace, env.s.ws_a);
    assert_eq!(joined.landing, Some(env.s.a_general));
    // A link with no landing channel: the app opens its default.
    let plain = alice
        .create_workspace_invite(env.s.ws_a, &WorkspaceInvite::join_link(5, 24))
        .await
        .unwrap();
    let bob = env.client("bob").await;
    assert_eq!(bob.join_workspace(&plain.link).await.unwrap().landing, None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_invite_is_previewed_without_using_it(pool: PgPool) {
    let env = env(pool).await;
    let alice = env.client("alice").await;
    let made = alice
        .create_workspace_invite(env.s.ws_a, &WorkspaceInvite::sign_up_link(1, 24))
        .await
        .unwrap();
    let code = yapp_protocol::invite::parse(&made.link).unwrap().code;
    // Before anyone is signed in on that server.
    let preview = ClientHandle::preview_invite(env.config(env.origin(), "visitor"), &code)
        .await
        .unwrap()
        .expect("this server says");
    assert_eq!(preview.workspace_name.as_deref(), Some("Workspace A"));
    // Which server a link is for, as the app checks before offering to join.
    let origin = env.origin().as_str().trim_end_matches('/').to_owned();
    assert!(alice.serves(&origin));
    assert!(!alice.serves("https://chat.example.org"));
    assert_eq!(
        alice.server_host(),
        origin.trim_start_matches("http://"),
        "host and port"
    );
    assert!(preview.creates_accounts);
    // Its one use is still there.
    ClientHandle::register(
        env.config(env.origin(), "dana"),
        NewAccount {
            invite: &made.link,
            username: "dana",
            display_name: "Dana Doe",
            password: NEW_PW,
        },
    )
    .await
    .unwrap();
    let e = ClientHandle::preview_invite(env.config(env.origin(), "visitor"), &code)
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::InvalidInvite), "used up: {e:?}");
}
