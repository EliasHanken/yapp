//! Creating workspaces and channels, and setting roles, from the client (M1 slice 4).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ConnectionState, WorkspaceInvite};
use yapp_domain::{ChannelKind, ChannelMedium, Role};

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
        (new.standing.role(), new.channels[0].name.as_str()),
        (Role::Owner, "general")
    );

    // A channel in a shared workspace reaches bob's running client by itself.
    let shared = env.s.ws_a;
    let ch = alice
        .create_channel(
            shared,
            "Game Night",
            ChannelKind::Public,
            ChannelMedium::Text,
        )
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
        alice
            .create_channel(ws, "what?", ChannelKind::Public, ChannelMedium::Text)
            .await,
        Err(ClientError::InvalidName(_))
    ));
    assert!(matches!(
        alice
            .create_channel(ws, "General", ChannelKind::Public, ChannelMedium::Text)
            .await,
        Err(ClientError::NameTaken)
    ));
    assert!(matches!(
        bob.create_channel(ws, "mine", ChannelKind::Public, ChannelMedium::Text)
            .await,
        Err(ClientError::Forbidden)
    ));
    assert!(matches!(
        bob.create_channel(env.s.ws_b, "mine", ChannelKind::Public, ChannelMedium::Text)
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
            .any(|w| w.id == ws && w.standing.role() == Role::Admin)
    };
    assert!(
        eventually(Duration::from_secs(5), bob_role).await,
        "bob's client learns it live"
    );
    bob.create_channel(ws, "admins-can", ChannelKind::Private, ChannelMedium::Text)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_removed_member_loses_the_workspace_and_its_messages_live(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    let online = |c: &yapp_client_core::ClientHandle| c.connection() == ConnectionState::Online;
    // Alice's client knows #general once it's online; sending sooner can race its sync.
    for c in [&alice, &bob] {
        assert!(eventually(Duration::from_secs(5), || async { online(c) }).await);
    }
    alice
        .send_message(env.s.a_general, "for members")
        .await
        .unwrap();
    let bob_has = || async {
        bob.search("members", 10)
            .map(|h| !h.is_empty())
            .unwrap_or(false)
    };
    assert!(eventually(Duration::from_secs(5), bob_has).await);

    // Private channel membership, as seen from the client.
    alice
        .add_channel_member(env.s.a_private, env.s.bob)
        .await
        .unwrap();
    let names: Vec<_> = alice
        .channel_members(env.s.a_private)
        .await
        .unwrap()
        .into_iter()
        .map(|u| u.username)
        .collect();
    assert_eq!(names, ["alice", "bob"]);

    alice.remove_member(env.s.ws_a, env.s.bob).await.unwrap();
    let gone = || async {
        bob.workspaces().unwrap().iter().all(|w| w.id != env.s.ws_a)
            && bob.search("members", 10).unwrap().is_empty()
    };
    assert!(
        eventually(Duration::from_secs(5), gone).await,
        "bob's device forgets the workspace and what was said in it"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_refused_request_says_why_in_plain_words(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    match alice.remove_member(env.s.ws_a, env.s.alice).await {
        Err(ClientError::Refused(why)) => assert_eq!(why, "the owner can't leave their workspace"),
        other => panic!(
            "expected a refusal, got {:?}",
            other.map_err(|e| e.to_string())
        ),
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_invite_link_joins_an_existing_account_to_a_workspace(pool: PgPool) {
    let env = Env::new(pool).await;
    let carol = env.client("carol").await;
    let bob = env.client("bob").await;
    let invite = carol
        .create_workspace_invite(env.s.ws_b, &WorkspaceInvite::join_link(5, 24))
        .await
        .unwrap();
    assert_eq!(carol.workspace_invites(env.s.ws_b).await.unwrap().len(), 1);

    assert!(matches!(
        bob.join_workspace("not a link").await,
        Err(ClientError::NotAnInvite)
    ));
    assert!(matches!(
        bob.join_workspace("").await,
        Err(ClientError::NotAnInvite)
    ));
    let code = invite.link.rsplit_once("/i/").unwrap().1;
    let elsewhere = format!("https://elsewhere.example/i/{code}");
    assert!(matches!(
        bob.join_workspace(&elsewhere).await,
        Err(ClientError::Refused(_))
    ));

    let ws = bob.join_workspace(&invite.link).await.unwrap().workspace;
    assert_eq!(ws, env.s.ws_b);
    assert!(
        bob.workspaces().unwrap().iter().any(|w| w.id == ws),
        "shown at once"
    );

    carol
        .revoke_workspace_invite(env.s.ws_b, invite.invite.id)
        .await
        .unwrap();
    assert!(
        carol
            .workspace_invites(env.s.ws_b)
            .await
            .unwrap()
            .is_empty()
    );
}

/// Behind a proxy, the inviter's app may reach the server on `127.0.0.1`; with
/// `--public-origin` set, the links it makes name the address everyone else uses (#91),
/// and the app still takes them as its own server's.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn invite_links_name_the_servers_public_origin(pool: PgPool) {
    const PUBLIC: &str = "https://chat.example.org";
    let config = yapp_server::app::Config {
        public_origin: Some(PUBLIC.into()),
        ..support::server_config()
    };
    let env = Env::with_config(pool, config).await;
    let carol = env.client("carol").await;
    let bob = env.client("bob").await;
    let online = |c: &yapp_client_core::ClientHandle| c.connection() == ConnectionState::Online;
    assert!(
        eventually(Duration::from_secs(5), || async {
            online(&carol) && online(&bob)
        })
        .await
    );

    let invite = carol
        .create_workspace_invite(env.s.ws_b, &WorkspaceInvite::join_link(5, 24))
        .await
        .unwrap();
    assert!(
        invite.link.starts_with(&format!("{PUBLIC}/i/yapp_i_")),
        "{} names the public origin",
        invite.link
    );

    let code = invite.link.rsplit_once("/i/").unwrap().1;
    let local = format!("{}/i/{code}", env.origin().as_str().trim_end_matches('/'));
    assert!(
        matches!(
            bob.join_workspace("https://elsewhere.example/i/yapp_i_x")
                .await,
            Err(ClientError::Refused(_))
        ),
        "another server's link is still refused"
    );
    assert_eq!(
        bob.join_workspace(&invite.link).await.unwrap().workspace,
        env.s.ws_b
    );
    assert_eq!(
        bob.join_workspace(&local).await.unwrap().workspace,
        env.s.ws_b,
        "the address the app uses still counts as this server"
    );
}
