//! Friends in the app's core (`friends.v1`, docs/plans/2026-12-20-friends.md), against
//! the real server: a request from one app to another, accepted, declined, cancelled
//! and ended, each heard live on every device; the lists kept for the next launch; who
//! can send you requests; and refusals in this app's words, one for any refused name.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually, server_config};
use yapp_client_core::friends::{FriendState, REFUSED, REQUEST_GONE};
use yapp_client_core::waves::Wave;
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{DmFrom, FriendRequestsFrom};
use yapp_protocol::friends::FriendRequestOutcome;
use yapp_protocol::reports::ReportReason;
use yapp_server::app::Config;

const T: Duration = support::PATIENCE;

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
    for gone in [
        desk.accept_friend_request(env.s.alice).await,
        desk.decline_friend_request(env.s.alice).await,
    ] {
        assert!(
            matches!(&gone, Err(ClientError::Refused(why)) if why == REQUEST_GONE),
            "{gone:?}"
        );
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn reporting_a_request_declines_it_and_tells_the_sender_nothing(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;

    alice.send_friend_request("carol").await.unwrap();
    assert!(
        eventually(T, || async {
            carol.friend_state(env.s.alice) == FriendState::AsksYou
        })
        .await
    );
    carol
        .report_friend_request(env.s.alice, ReportReason::Spam, " pestering ")
        .await
        .unwrap();
    assert_eq!(
        carol.friend_state(env.s.alice),
        FriendState::None,
        "declined when the report returns"
    );
    assert_eq!(
        alice.friend_lists().outgoing.len(),
        1,
        "to alice it's still sent"
    );
    // Only a request waiting on you can be reported.
    assert!(matches!(
        carol
            .report_friend_request(env.s.alice, ReportReason::Spam, "")
            .await,
        Err(ClientError::Refused(why)) if why == REQUEST_GONE
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn reporting_a_request_cancelled_meanwhile_says_its_gone_and_drops_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    alice.send_friend_request("carol").await.unwrap();
    assert!(
        eventually(T, || async {
            carol.friend_state(env.s.alice) == FriendState::AsksYou
        })
        .await
    );
    // Alice and carol share nothing, so alice's list shows the request by the name she
    // typed, not by who carol is: cancel it by its id from the sent list.
    let sent = alice.friend_lists().outgoing;
    assert_eq!(sent.len(), 1, "alice's request is listed");
    alice.cancel_friend_request(sent[0].id).await.unwrap();
    // Whether or not carol has heard yet, the report finds nothing and says so.
    assert!(matches!(
        carol
            .report_friend_request(env.s.alice, ReportReason::Spam, "")
            .await,
        Err(ClientError::Refused(why)) if why == REQUEST_GONE
    ));
    assert_eq!(
        carol.friend_state(env.s.alice),
        FriendState::None,
        "gone from carol's list when the answer comes"
    );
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

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn every_refused_name_reads_the_same_and_leaves_the_lists_as_they_were(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    let robot = yapp_server::testing::insert_user(&env.pool, "robot", "!").await;
    let gone = yapp_server::testing::insert_user(&env.pool, "gone", "!").await;
    for (sql, who) in [
        ("UPDATE users SET kind = 'bot' WHERE id = $1", robot),
        ("UPDATE users SET deleted_at = now() WHERE id = $1", gone),
    ] {
        sqlx::query(sql)
            .bind(who.as_uuid())
            .execute(&env.pool)
            .await
            .unwrap();
    }
    // Bob blocked alice: her request to him looks sent, as to anyone.
    let bob = env.client("bob").await;
    online(&bob).await;
    bob.block(env.s.alice).await.unwrap();
    alice.send_friend_request("carol").await.unwrap();
    let before = alice.friend_lists();
    for name in ["nobody-has-this", "robot", "gone"] {
        match alice.send_friend_request(name).await {
            Err(ClientError::Refused(why)) => assert_eq!(why, REFUSED, "{name}"),
            other => panic!("{name}: expected the refusal, got {other:?}"),
        }
        assert_eq!(alice.friend_lists(), before, "{name}: nothing changed");
    }
    assert_eq!(
        alice.send_friend_request("bob").await.unwrap(),
        FriendRequestOutcome::Sent,
        "someone who blocked you can't be told from anyone else"
    );
}

/// The cache file `c` writes to.
fn cache_file(env: &Env, name: &str) -> std::path::PathBuf {
    let mut stack = vec![env.dir.path().join(name)];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "sqlite3") {
                return path;
            }
        }
    }
    panic!("no cache under {name}")
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_change_that_went_through_is_ok_even_when_reading_the_lists_after_fails(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    carol.send_friend_request("alice").await.unwrap();
    assert!(
        eventually(T, || async {
            alice.friend_state(env.s.carol) == FriendState::AsksYou
        })
        .await
    );
    // Break alice's cache under her: keeping the lists after the change fails.
    rusqlite::Connection::open(cache_file(&env, "alice"))
        .unwrap()
        .execute_batch("DROP TABLE friends;")
        .unwrap();
    alice.accept_friend_request(env.s.carol).await.unwrap();
    assert_eq!(
        alice.friend_state(env.s.carol),
        FriendState::Friends,
        "what's shown changed anyway"
    );
    assert!(
        eventually(T, || async {
            carol.friend_state(env.s.alice) == FriendState::Friends
        })
        .await
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn blocking_a_friend_takes_them_off_the_lists_when_it_returns(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    alice.send_friend_request("carol").await.unwrap();
    assert!(
        eventually(T, || async {
            carol.friend_state(env.s.alice) == FriendState::AsksYou
        })
        .await
    );
    carol.accept_friend_request(env.s.alice).await.unwrap();
    assert_eq!(carol.friend_state(env.s.alice), FriendState::Friends);
    carol.block(env.s.alice).await.unwrap();
    assert_eq!(
        carol.friend_state(env.s.alice),
        FriendState::None,
        "read again before block returns, not when the server's signal comes"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_wave_shows_at_the_friends_app_and_is_answered_once(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let carol = env.client("carol").await;
    online(&alice).await;
    online(&carol).await;
    assert!(alice.server_has_waves());
    let (a, c) = (env.s.alice, env.s.carol);
    assert!(alice.wave(c).await.is_err(), "not a friend yet");
    assert_eq!(
        alice.wave_with(c),
        Wave::None,
        "and it isn't said to be waved"
    );

    alice.send_friend_request("carol").await.unwrap();
    carol.accept_friend_request(a).await.unwrap();
    alice.wave(c).await.unwrap();
    assert_eq!(alice.wave_with(c), Wave::Yours);
    assert!(eventually(T, || async { carol.wave_with(a) == Wave::Theirs }).await);

    let mut alices = alice.events();
    carol.wave(a).await.unwrap();
    assert_eq!(carol.wave_with(a), Wave::None, "answered");
    let answered = tokio::time::timeout(T, async {
        loop {
            if let Ok(ClientEvent::Waved { from, answers }) = alices.recv().await {
                break (from, answers);
            }
        }
    });
    assert_eq!(answered.await.unwrap(), (c, true));
    assert_eq!(alice.wave_with(c), Wave::None, "nobody owes one");
}

/// Another device's wave rests here too; a refusal for doing too much at once is one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn only_the_waves_own_limit_means_it_was_waved(pool: PgPool) {
    let env = Env::with_config(
        pool,
        Config {
            changes: (2, Duration::from_secs(3600)),
            ..server_config()
        },
    )
    .await;
    let alice = env.client("alice").await;
    let tablet = env.config(env.origin(), "alice-tablet");
    let tablet = ClientHandle::login(tablet, "alice", PW, None)
        .await
        .unwrap();
    let carol = env.client("carol").await;
    let bob = env.client("bob").await;
    for c in [&alice, &tablet, &carol, &bob] {
        online(c).await;
    }
    let (a, c) = (env.s.alice, env.s.carol);
    alice.send_friend_request("carol").await.unwrap();
    carol.accept_friend_request(a).await.unwrap();
    alice.send_friend_request("bob").await.unwrap();
    bob.accept_friend_request(a).await.unwrap();

    alice.wave(c).await.unwrap();
    tablet.wave(c).await.unwrap();
    assert_eq!(tablet.wave_with(c), Wave::Yours);
    let refused = alice.wave(env.s.bob).await;
    assert!(
        matches!(refused, Err(ClientError::RateLimited { limit: None, .. })),
        "{refused:?}"
    );
    assert_eq!(alice.wave_with(env.s.bob), Wave::None);
}
