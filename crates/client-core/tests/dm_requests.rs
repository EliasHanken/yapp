//! DM safety in the app's core (`dm_requests.v1`, docs/plans/2026-12-20-dm-safety.md),
//! against the real server: who can message you, a request held until you accept it
//! (then it's one of your conversations), ignoring it on every device, and a plain
//! reason when someone takes messages only from people they already talk to.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually};
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::DmFrom;

const T: Duration = Duration::from_secs(10);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_request_waits_until_you_accept_it_then_is_one_of_your_conversations(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    assert!(alice.server_has_dm_requests());
    assert_eq!(alice.dm_from().await.unwrap(), DmFrom::Workspaces);
    alice.set_dm_from(DmFrom::Requests).await.unwrap();
    assert_eq!(alice.dm_from().await.unwrap(), DmFrom::Requests);
    let mut events = alice.events();

    let dm = bob.open_direct(&[env.s.alice]).await.unwrap();
    bob.send_message(dm, "hi alice, from the meetup")
        .await
        .unwrap();
    assert!(
        eventually(T, || async { !alice.dm_requests().is_empty() }).await,
        "the request reaches alice live"
    );
    let request = alice.dm_requests().remove(0);
    assert_eq!(request.id, dm);
    assert_eq!(request.latest.author_id, env.s.bob);
    assert_eq!(request.latest.text, "hi alice, from the meetup");
    let told = tokio::time::timeout(T, async {
        loop {
            if let Ok(ClientEvent::DmRequestsChanged) = events.recv().await {
                break;
            }
        }
    })
    .await;
    assert!(told.is_ok(), "the app is told");
    assert!(
        !alice.directs().unwrap().iter().any(|d| d.id == dm),
        "not one of her conversations yet"
    );
    let read = alice.dm_request_messages(dm).await.unwrap();
    assert_eq!(read.len(), 1, "she can read it to decide");
    assert_eq!(read[0].body, "hi alice, from the meetup");

    alice.accept_dm_request(dm).await.unwrap();
    assert!(alice.directs().unwrap().iter().any(|d| d.id == dm));
    assert!(alice.dm_requests().is_empty());
    alice.send_message(dm, "hi bob").await.unwrap();
    let bob_got = || async {
        let Ok(v) = bob.open_channel(dm) else {
            return false;
        };
        v.rows(0..v.len())
            .unwrap()
            .iter()
            .any(|m| m.body == "hi bob")
    };
    assert!(eventually(T, bob_got).await);
}

/// The bodies `c` holds for `channel`, oldest first, read the usual way.
fn held(c: &ClientHandle, channel: yapp_domain::ChannelId) -> Vec<String> {
    let v = c.open_channel(channel).unwrap();
    v.rows(0..v.len())
        .unwrap()
        .into_iter()
        .map(|m| m.body)
        .collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_accepted_request_comes_with_what_was_written_before(pool: PgPool) {
    let env = Env::new(pool).await;
    let desk = env.client("alice").await;
    let laptop = ClientHandle::login(env.config(env.origin(), "alice-laptop"), "alice", PW, None)
        .await
        .unwrap();
    let bob = env.client("bob").await;
    for c in [&desk, &laptop, &bob] {
        online(c).await;
    }
    desk.set_dm_from(DmFrom::Requests).await.unwrap();
    let dm = bob.open_direct(&[env.s.alice]).await.unwrap();
    bob.send_message(dm, "hi alice").await.unwrap();
    bob.send_message(dm, "from the meetup").await.unwrap();
    assert!(
        eventually(T, || async {
            desk.dm_requests()
                .first()
                .is_some_and(|r| r.latest.text == "from the meetup")
        })
        .await
    );

    desk.accept_dm_request(dm).await.unwrap();
    assert_eq!(
        held(&desk, dm),
        ["hi alice", "from the meetup"],
        "held when accepting returns"
    );
    // The other device hears of it from the server, and catches up too.
    assert!(
        eventually(T, || async {
            laptop.directs().unwrap().iter().any(|d| d.id == dm)
                && held(&laptop, dm) == ["hi alice", "from the meetup"]
        })
        .await,
        "the laptop holds the earlier messages: {:?}",
        laptop.open_channel(dm).map(|v| v.len())
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn ignoring_a_request_drops_it_on_every_device(pool: PgPool) {
    let env = Env::new(pool).await;
    let desk = env.client("alice").await;
    let laptop = ClientHandle::login(env.config(env.origin(), "alice-laptop"), "alice", PW, None)
        .await
        .unwrap();
    let bob = env.client("bob").await;
    for c in [&desk, &laptop, &bob] {
        online(c).await;
    }
    desk.set_dm_from(DmFrom::Requests).await.unwrap();
    let dm = bob.open_direct(&[env.s.alice]).await.unwrap();
    bob.send_message(dm, "hello?").await.unwrap();
    assert!(eventually(T, || async { laptop.dm_requests().len() == 1 }).await);

    desk.ignore_dm_request(dm).await.unwrap();
    assert!(desk.dm_requests().is_empty());
    assert!(
        eventually(T, || async { laptop.dm_requests().is_empty() }).await,
        "the laptop hears of it"
    );
    assert!(matches!(
        desk.accept_dm_request(dm).await,
        Err(ClientError::NotFound)
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_who_takes_messages_only_from_people_they_talk_to_is_refused_by_name(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    alice.set_dm_from(DmFrom::Existing).await.unwrap();
    match bob.open_direct(&[env.s.alice]).await {
        Err(ClientError::Refused(why)) => {
            assert!(
                why.contains("Alice") && why.contains("already talk"),
                "{why}"
            )
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(
        matches!(
            alice.set_dm_from(DmFrom::Unknown).await,
            Err(ClientError::Refused(_))
        ),
        "a choice this app doesn't know is never sent"
    );
}
