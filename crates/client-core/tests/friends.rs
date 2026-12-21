//! Friends in the app's core (`friends.v1`, docs/plans/2026-12-20-friends.md), against
//! the real server: a request from one app to another, accepted, declined, cancelled
//! and ended, each heard live on every device; the lists kept for the next launch; who
//! can send you requests; and refusals in this app's words, one for any refused name.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually};
use yapp_client_core::friends::{FriendState, REFUSED};
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{DmFrom, FriendRequestsFrom};
use yapp_protocol::friends::FriendRequestOutcome;

const T: Duration = Duration::from_secs(10);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// Wait for `FriendsChanged` on `events`.
async fn told(events: &mut tokio::sync::broadcast::Receiver<ClientEvent>) -> bool {
    tokio::time::timeout(T, async {
        loop {
            if let Ok(ClientEvent::FriendsChanged) = events.recv().await {
                break;
            }
        }
    })
    .await
    .is_ok()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_request_goes_from_one_app_to_another_and_both_hear_each_step(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    assert!(alice.server_has_friends());
    let mut carols = carol.events();

    // Alice and carol share nothing: she asks by name, as typed from a mention.
    let sent = alice.send_friend_request(" @Carol ").await.unwrap();
    assert_eq!(sent, FriendRequestOutcome::Sent);
    let out = alice.friend_lists().outgoing;
    assert_eq!(out.len(), 1, "held when sending returns");
    assert_eq!(out[0].username, "Carol", "the name as typed");
    assert_eq!(out[0].user_id, None, "a stranger's id isn't shown");
    assert!(told(&mut carols).await, "carol's app is told");
    assert!(
        eventually(T, || async {
            carol.friend_state(env.s.alice) == FriendState::AsksYou
        })
        .await
    );

    let mut alices = alice.events();
    carol.accept_friend_request(env.s.alice).await.unwrap();
    assert_eq!(carol.friend_state(env.s.alice), FriendState::Friends);
    assert!(told(&mut alices).await);
    assert!(
        eventually(T, || async {
            alice.friend_state(env.s.carol) == FriendState::Friends
        })
        .await
    );
    assert!(alice.friend_lists().outgoing.is_empty());

    carol.remove_friend(env.s.alice).await.unwrap();
    assert_eq!(carol.friend_state(env.s.alice), FriendState::None);
    assert!(
        eventually(T, || async { alice.friend_lists().friends.is_empty() }).await,
        "alice hears it ended"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn declining_and_cancelling_reach_every_device_and_tell_the_sender_nothing(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let desk = env.client("bob").await;
    let laptop = ClientHandle::login(env.config(env.origin(), "bob-laptop"), "bob", PW, None)
        .await
        .unwrap();
    for c in [&alice, &desk, &laptop] {
        online(c).await;
    }

    // Alice and bob share a workspace, so her request shows who it went to.
    alice.send_friend_request_to(env.s.bob).await.unwrap();
    let id = match alice.friend_state(env.s.bob) {
        FriendState::Asked(id) => id,
        other => panic!("expected a sent request, got {other:?}"),
    };
    assert!(
        eventually(T, || async {
            laptop.friend_state(env.s.alice) == FriendState::AsksYou
        })
        .await
    );
    desk.decline_friend_request(env.s.alice).await.unwrap();
    assert!(desk.friend_lists().incoming.is_empty());
    assert!(
        eventually(T, || async { laptop.friend_lists().incoming.is_empty() }).await,
        "the laptop hears of it"
    );
    assert_eq!(
        alice.friend_state(env.s.bob),
        FriendState::Asked(id),
        "to alice it's still sent"
    );

    alice.cancel_friend_request(id).await.unwrap();
    assert!(alice.friend_lists().outgoing.is_empty());
    assert!(matches!(
        desk.accept_friend_request(env.s.alice).await,
        Err(ClientError::NotFound)
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn asking_someone_who_asked_you_makes_you_friends(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    carol.send_friend_request("alice").await.unwrap();
    let crossed = alice.send_friend_request("carol").await.unwrap();
    assert_eq!(crossed, FriendRequestOutcome::Friends);
    assert_eq!(alice.friend_state(env.s.carol), FriendState::Friends);
    assert!(matches!(
        alice.send_friend_request("carol").await,
        Err(ClientError::Refused(why)) if why == "You're friends already."
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_lists_show_at_once_on_the_next_launch_even_offline(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    carol.send_friend_request("alice").await.unwrap();
    alice.accept_friend_request(env.s.carol).await.unwrap();
    alice.send_friend_request("bob").await.unwrap();
    let held = alice.friend_lists();
    alice.shutdown().await;
    env.stop_server().await;

    let again = ClientHandle::restore(env.config(env.origin(), "alice"))
        .await
        .unwrap()
        .expect("a stored session");
    assert_eq!(
        again.friend_lists(),
        held,
        "from the cache, before any server"
    );
    assert_eq!(again.friend_state(env.s.carol), FriendState::Friends);
    assert!(
        matches!(
            again.remove_friend(env.s.carol).await,
            Err(ClientError::ServerOutdated)
        ),
        "not connected yet: nothing is asked"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_refused_name_reads_the_same_whatever_the_reason(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    carol
        .set_friend_requests_from(FriendRequestsFrom::Nobody)
        .await
        .unwrap();
    assert_eq!(
        carol.friend_requests_from().await.unwrap(),
        FriendRequestsFrom::Nobody
    );
    let nobody = alice.send_friend_request("nobody-has-this").await;
    let closed = alice.send_friend_request("carol").await;
    for (what, got) in [("no such name", nobody), ("a closed setting", closed)] {
        match got {
            Err(ClientError::Refused(why)) => {
                assert_eq!(why, REFUSED, "{what}");
                assert!(!why.contains("carol") && !why.contains("nobody-has-this"));
            }
            other => panic!("{what}: expected the refusal, got {other:?}"),
        }
    }
    assert!(matches!(
        alice.send_friend_request("   ").await,
        Err(ClientError::Refused(_))
    ));
    assert!(
        matches!(
            carol
                .set_friend_requests_from(FriendRequestsFrom::Unknown)
                .await,
            Err(ClientError::Refused(_))
        ),
        "a choice this app doesn't know is never sent"
    );

    // Someone you blocked: you're told why, since you decided it.
    alice.block(env.s.bob).await.unwrap();
    match alice.send_friend_request("bob").await {
        Err(ClientError::Refused(why)) => assert!(why.contains("blocked"), "{why}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn friends_only_is_a_choice_the_app_can_make(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    alice.set_dm_from(DmFrom::Friends).await.unwrap();
    assert_eq!(alice.dm_from().await.unwrap(), DmFrom::Friends);
    // A friend you share nothing with can start a conversation with you.
    carol.send_friend_request("alice").await.unwrap();
    alice.accept_friend_request(env.s.carol).await.unwrap();
    assert!(
        eventually(T, || async {
            carol.friend_state(env.s.alice) == FriendState::Friends
        })
        .await
    );
    carol.open_direct(&[env.s.alice]).await.unwrap();
    // Bob shares a workspace with her, but isn't a friend.
    let bob = env.client("bob").await;
    match bob.open_direct(&[env.s.alice]).await {
        Err(ClientError::Refused(why)) => assert!(why.contains("friends"), "{why}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
}
