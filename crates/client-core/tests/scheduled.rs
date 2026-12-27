//! Sending later and silently from the client (#165): a silent message is unread but no
//! mention badge; scheduled messages are listed on all your devices, fetched on
//! connecting, changed and cancelled, and one the server couldn't send is reported once.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually, server_config};
use time::OffsetDateTime;
use tokio::sync::broadcast::Receiver;
use yapp_client_core::cache::MessageView;
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState, SendOptions};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::scheduled::{EditScheduledRequest, ScheduledMessageDto};
use yapp_server::app::Config;

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn quick() -> Config {
    Config {
        scheduled_every: Duration::from_millis(50),
        ..server_config()
    }
}

fn in_ms(ms: i64) -> OffsetDateTime {
    OffsetDateTime::now_utc() + time::Duration::milliseconds(ms)
}

const HOUR: i64 = 3_600_000;

/// As if `hours` had gone by for all that waits: a test changes what it wants in its own
/// time first, and then what's due by now is due at once.
async fn hours_pass(env: &Env, hours: i32) {
    sqlx::query("UPDATE scheduled_messages SET send_at = send_at - make_interval(hours => $1)")
        .bind(hours)
        .execute(&env.pool)
        .await
        .unwrap();
}

/// Take `user` out of the workspace: what they scheduled there can't be sent any more.
async fn remove_member(env: &Env, user: UserId) {
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(user.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
}

/// The next ones said to have failed.
async fn told_of_failure(events: &mut Receiver<ClientEvent>) -> Vec<ScheduledMessageDto> {
    tokio::time::timeout(T, async {
        loop {
            if let Ok(ClientEvent::ScheduledChanged { newly_failed }) = events.recv().await
                && !newly_failed.is_empty()
            {
                return newly_failed;
            }
        }
    })
    .await
    .expect("told in time")
}

fn last(c: &ClientHandle, ch: ChannelId) -> Option<MessageView> {
    let v = c.open_channel(ch).ok()?;
    let n = v.len();
    (n > 0).then(|| v.rows(n - 1..n).unwrap().pop()).flatten()
}

fn badge(c: &ClientHandle, ch: ChannelId) -> Option<(u32, u32)> {
    let channel = c
        .workspaces()
        .ok()?
        .into_iter()
        .flat_map(|w| w.channels)
        .find(|x| x.id == ch)?;
    Some((channel.unread, channel.mentions))
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_silent_mention_is_unread_without_a_mention_badge(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let quiet = SendOptions {
        silent: true,
        ..SendOptions::default()
    };
    alice
        .send_with(ch, "@bob whenever you have time", Vec::new(), quiet)
        .await
        .unwrap();
    assert!(eventually(T, || async { badge(&bob, ch) == Some((1, 0)) }).await);
    assert!(last(&bob, ch).unwrap().silent);
    assert!(last(&alice, ch).unwrap().silent, "the sender's copy too");
    alice.send_message(ch, "@bob now, please").await.unwrap();
    assert!(eventually(T, || async { badge(&bob, ch) == Some((2, 1)) }).await);
    assert!(!last(&bob, ch).unwrap().silent);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn scheduled_messages_are_listed_on_every_device_and_go_out_on_time(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;

    let waiting = alice
        .schedule_message(
            ch,
            "standup in five",
            in_ms(3 * HOUR),
            SendOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(alice.scheduled(), std::slice::from_ref(&waiting));
    // Another device of Alice's fetches the list on connecting.
    let laptop = ClientHandle::login(env.config(env.origin(), "alice-laptop"), "alice", PW, None)
        .await
        .unwrap();
    online(&laptop).await;
    assert!(eventually(T, || async { laptop.scheduled() == [waiting.clone()] }).await);
    assert!(bob.scheduled().is_empty());

    // An edit shows everywhere; then it goes out at its new time.
    let edit = EditScheduledRequest {
        body: Some("standup now".into()),
        send_at: Some(in_ms(HOUR)),
        silent: None,
    };
    let edited = alice.edit_scheduled(waiting.id, edit).await.unwrap();
    assert_eq!(edited.body, "standup now");
    assert!(eventually(T, || async { laptop.scheduled() == [edited.clone()] }).await);
    // Past its new time, and not its old one.
    hours_pass(&env, 2).await;
    let arrived = || async { last(&bob, ch).is_some_and(|m| m.body == "standup now") };
    assert!(eventually(T, arrived).await);
    assert!(eventually(T, || async { alice.scheduled().is_empty() }).await);
    assert!(eventually(T, || async { laptop.scheduled().is_empty() }).await);
    // The sender stops with the server, before the test database goes.
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_cancelled_one_never_goes_out(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let waiting = alice
        .schedule_message(ch, "oops", in_ms(HOUR), SendOptions::default())
        .await
        .unwrap();
    alice.cancel_scheduled(waiting.id).await.unwrap();
    assert!(alice.scheduled().is_empty());
    // One for later than that goes out, and it didn't before it.
    alice
        .schedule_message(ch, "all good", in_ms(2 * HOUR), SendOptions::default())
        .await
        .unwrap();
    hours_pass(&env, 3).await;
    assert!(eventually(T, || async { last(&alice, ch).is_some() }).await);
    let sent = alice.open_channel(ch).unwrap();
    let sent = sent.rows(0..sent.len()).unwrap();
    let bodies: Vec<_> = sent.iter().map(|m| m.body.as_str()).collect();
    assert_eq!(bodies, ["all good"]);
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_that_can_no_longer_be_sent_is_reported_once(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let mut events = bob.events();
    let waiting = bob
        .schedule_message(
            env.s.a_general,
            "too late",
            in_ms(HOUR),
            SendOptions::default(),
        )
        .await
        .unwrap();
    remove_member(&env, env.s.bob).await;
    hours_pass(&env, 2).await;
    let failed = told_of_failure(&mut events).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].id, waiting.id);
    assert!(failed[0].failed.is_some());
    assert_eq!(bob.scheduled().len(), 1, "kept until removed");
    bob.cancel_scheduled(waiting.id).await.unwrap();
    assert!(bob.scheduled().is_empty());
    env.stop_server().await;
}

/// Schedule "soon" in the first channel, and hold the server's answer to that back while the
/// message comes to its end in `ending`; then let the answer through.
async fn schedule_answered_late(
    env: &Env,
    way: &FaultProxy,
    c: &ClientHandle,
    ending: impl AsyncFnOnce(),
) -> ScheduledMessageDto {
    let ch = env.s.a_general;
    let request = format!("POST /v1/channels/{ch}/scheduled");
    way.hold_answers(Some(&request));
    let scheduling = {
        let c = c.clone();
        tokio::spawn(async move {
            c.schedule_message(ch, "soon", in_ms(HOUR), SendOptions::default())
                .await
        })
    };
    assert!(eventually(T, || way.holds_answer(&request)).await);
    assert!(eventually(T, || async { c.scheduled().len() == 1 }).await);
    ending().await;
    way.hold_answers(None);
    scheduling.await.unwrap().unwrap()
}

/// The answer to scheduling says it waits; the server said since that it couldn't be sent.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_failure_stays_when_the_answer_to_scheduling_comes_after_it(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let way = FaultProxy::start(env.addr).await;
    let bob = env.client_via(&way, "bob").await;
    online(&bob).await;
    let mut events = bob.events();
    let waiting = schedule_answered_late(&env, &way, &bob, async || {
        remove_member(&env, env.s.bob).await;
        hours_pass(&env, 2).await;
        assert_eq!(told_of_failure(&mut events).await.len(), 1);
    })
    .await;
    let held = bob.scheduled();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].id, waiting.id);
    assert!(held[0].failed.is_some(), "it doesn't wait any more");
    env.stop_server().await;
}

/// The same, for one that has gone out: it doesn't come back as waiting.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sent_one_stays_gone_when_the_answer_to_scheduling_comes_after_it(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let way = FaultProxy::start(env.addr).await;
    let alice = env.client_via(&way, "alice").await;
    online(&alice).await;
    schedule_answered_late(&env, &way, &alice, async || {
        hours_pass(&env, 2).await;
        assert!(eventually(T, || async { alice.scheduled().is_empty() }).await);
    })
    .await;
    assert_eq!(alice.scheduled(), []);
    env.stop_server().await;
}

/// The list read on connecting is older than what the server said while it was on its way.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_change_while_the_list_is_fetched_isnt_undone_by_it(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let waiting = alice
        .schedule_message(
            env.s.a_general,
            "never mind",
            in_ms(HOUR),
            SendOptions::default(),
        )
        .await
        .unwrap();

    let way = FaultProxy::start(env.addr).await;
    let fetching = "GET /v1/scheduled";
    way.hold_answers(Some(fetching));
    let origin = format!("http://{}", way.addr()).parse().unwrap();
    let laptop = ClientHandle::login(env.config(origin, "alice-laptop"), "alice", PW, None)
        .await
        .unwrap();
    let mut events = laptop.events();
    assert!(eventually(T, || way.holds_answer(fetching)).await);
    let changed = async |events: &mut Receiver<ClientEvent>| {
        let heard = async {
            while !matches!(
                events.recv().await,
                Ok(ClientEvent::ScheduledChanged { .. })
            ) {}
        };
        tokio::time::timeout(T, heard).await.expect("told in time");
    };
    alice.cancel_scheduled(waiting.id).await.unwrap();
    changed(&mut events).await;
    assert_eq!(laptop.scheduled(), []);
    way.hold_answers(None);
    changed(&mut events).await;
    assert_eq!(laptop.scheduled(), [], "it was cancelled");
    env.stop_server().await;
}
