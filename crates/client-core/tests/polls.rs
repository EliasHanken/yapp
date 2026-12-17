//! Polls from the client (#161): posted where you write, a vote shown at once and live
//! elsewhere, your picks on your other devices, a refused vote rolled back, kept in the
//! cache through reconnecting, in threads too.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually};
use yapp_client_core::cache::MessageView;
use yapp_client_core::error::ClientError;
use yapp_client_core::polls::{PollAt, PollPlace};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, MessageId, PollChoice};
use yapp_protocol::polls::{NewPoll, PollDto};

/// How long a test waits for something that must happen. Generous because a loaded
/// machine or a shared CI runner can stall for seconds; a passing test never waits this
/// long.
const PATIENCE: Duration = Duration::from_secs(20);

async fn online(c: &ClientHandle) {
    assert!(
        eventually(PATIENCE, || async {
            c.connection() == ConnectionState::Online
        })
        .await
    );
}

fn lunch(choice: PollChoice) -> NewPoll {
    NewPoll {
        question: "Lunch on Friday?".into(),
        options: vec!["Pizza".into(), "Sushi".into()],
        choice,
        ends_in_secs: None,
    }
}

fn last(c: &ClientHandle, ch: ChannelId) -> Option<MessageView> {
    let v = c.open_channel(ch).ok()?;
    let n = v.len();
    (n > 0).then(|| v.rows(n - 1..n).unwrap().pop()).flatten()
}

/// The last message's poll as shown here: (counts, how many of the picks are mine).
fn seen(c: &ClientHandle, ch: ChannelId) -> Option<(Vec<u32>, usize)> {
    let m = last(c, ch)?;
    let poll = c.poll_shown(m.id?, m.poll.as_ref()?);
    Some((
        poll.options.iter().map(|o| o.votes).collect(),
        poll.mine.unwrap_or_default().len(),
    ))
}

fn at(ch: ChannelId, m: &MessageView) -> (PollAt, PollDto) {
    let at = PollAt {
        channel: ch,
        message: m.id.unwrap(),
        thread_root: m.thread_root,
    };
    (at, m.poll.clone().unwrap())
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_vote_shows_here_at_once_live_elsewhere_and_as_yours_on_your_other_device(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let bob_laptop = ClientHandle::login(env.config(env.origin(), "bob-laptop"), "bob", PW)
        .await
        .unwrap();
    for c in [&alice, &bob, &bob_laptop] {
        online(c).await;
    }
    let ch = env.s.a_general;
    alice
        .send_poll(ch, PollPlace::default(), lunch(PollChoice::One))
        .await
        .unwrap();
    let mine = last(&alice, ch).unwrap();
    assert_eq!(mine.body, "Lunch on Friday?");
    assert_eq!(seen(&alice, ch), Some((vec![0, 0], 0)), "at once, here");
    assert!(
        eventually(PATIENCE, || async {
            seen(&bob, ch).is_some() && seen(&bob_laptop, ch).is_some()
        })
        .await
    );

    let (poll, held) = at(ch, &last(&bob, ch).unwrap());
    let pizza = held.options[0].id;
    bob.vote(poll, &held, pizza, true).await.unwrap();
    assert_eq!(seen(&bob, ch), Some((vec![1, 0], 1)));
    assert!(
        eventually(PATIENCE, || async {
            seen(&alice, ch) == Some((vec![1, 0], 0))
        })
        .await
    );
    assert!(
        eventually(PATIENCE, || async {
            seen(&bob_laptop, ch) == Some((vec![1, 0], 1))
        })
        .await,
        "your other device marks it yours"
    );

    // One choice: Sushi replaces Pizza, from the device that holds the vote.
    let (poll, held) = at(ch, &last(&bob_laptop, ch).unwrap());
    bob_laptop
        .vote(poll, &held, held.options[1].id, true)
        .await
        .unwrap();
    assert_eq!(seen(&bob_laptop, ch), Some((vec![0, 1], 1)));
    assert!(
        eventually(PATIENCE, || async {
            seen(&bob, ch) == Some((vec![0, 1], 1))
        })
        .await
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_refused_vote_goes_back_to_what_the_server_said(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice
        .send_poll(ch, PollPlace::default(), lunch(PollChoice::Many))
        .await
        .unwrap();
    assert!(eventually(PATIENCE, || async { seen(&bob, ch).is_some() }).await);
    let (poll, held) = at(ch, &last(&bob, ch).unwrap());
    // alice closes it before bob's vote gets there.
    alice.close_poll(poll).await.unwrap();
    let mut events = bob.events();
    let err = bob
        .vote(poll, &held, held.options[0].id, true)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ClientError::Refused(why) if why.contains("ended")),
        "{err:?}"
    );
    assert_eq!(bob.poll_shown(poll.message, &held), held, "rolled back");
    let mut told = 0;
    while let Ok(event) = events.try_recv() {
        if matches!(event, ClientEvent::MessagesChanged { channel_id } if channel_id == ch) {
            told += 1;
        }
    }
    assert!(told >= 2, "shown, then taken back");
    assert!(
        eventually(PATIENCE, || async {
            last(&bob, ch)
                .and_then(|m| m.poll)
                .is_some_and(|p| p.closed)
        })
        .await,
        "the close arrived live"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn votes_missed_while_offline_arrive_on_reconnecting(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice
        .send_poll(ch, PollPlace::default(), lunch(PollChoice::One))
        .await
        .unwrap();
    assert!(eventually(PATIENCE, || async { seen(&bob, ch).is_some() }).await);

    env.stop_server().await;
    // Alice too: the vote reaches her live, so she must be connected again first. Right
    // after the stop either can still look `Online` (a Windows run on #184), so
    // wait for both to notice before waiting for them to be back.
    support::noticed_down(&[&alice, &bob]).await;
    env.start_server().await;
    support::back_online(&[&alice, &bob]).await;
    let (poll, held) = at(ch, &last(&bob, ch).unwrap());
    bob.vote(poll, &held, held.options[1].id, true)
        .await
        .unwrap();
    assert!(
        eventually(PATIENCE, || async {
            seen(&alice, ch) == Some((vec![0, 1], 0))
        })
        .await,
        "{:?}, alice {:?}",
        seen(&alice, ch),
        alice.connection()
    );
    // Stopped here, the pool's cleanup doesn't wait out the clients' connections.
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_poll_in_a_thread_is_edited_and_voted_on_there(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice.send_message(ch, "plans").await.unwrap();
    assert!(
        eventually(PATIENCE, || async {
            last(&alice, ch).and_then(|m| m.id).is_some()
        })
        .await
    );
    let root: MessageId = last(&alice, ch).unwrap().id.unwrap();
    let place = PollPlace {
        thread_root: Some(root),
        reply_to: None,
    };
    alice
        .send_poll(ch, place, lunch(PollChoice::One))
        .await
        .unwrap();
    let in_thread = |c: &ClientHandle| {
        let v = c.open_thread(ch, root).ok()?;
        let n = v.len();
        v.rows(0..n).ok()?.into_iter().find(|m| m.poll.is_some())
    };
    let m = in_thread(&alice).expect("shown in the thread");
    let (poll, _) = at(ch, &m);
    assert_eq!(poll.thread_root, Some(root));
    alice
        .edit_poll(
            poll,
            "Lunch on Saturday?",
            Some(vec!["Ramen".into(), "Tacos".into()]),
        )
        .await
        .unwrap();
    let edited = in_thread(&alice).unwrap();
    assert_eq!(edited.body, "Lunch on Saturday?");
    let held = edited.poll.unwrap();
    assert_eq!(held.options[0].text, "Ramen");
    alice
        .vote(poll, &held, held.options[0].id, true)
        .await
        .unwrap();
    let voted = in_thread(&alice).unwrap().poll.unwrap();
    assert_eq!(
        (voted.options[0].votes, voted.mine),
        (1, Some(vec![held.options[0].id]))
    );
    let voters = bob.poll_voters(poll).await.unwrap();
    assert_eq!(voters[0].voters[0].username, "alice");
}
