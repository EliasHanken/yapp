//! Calls in direct messages and groups from the client (M2a slice 8): joining a
//! conversation's voice room starts or answers its call, a call ringing you shows in
//! `incoming_calls` on every device until it's answered, declined or over, and the
//! conversation keeps a record of it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, back_online, cut_off, eventually};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{
    ClientError, ClientEvent, ClientHandle, ConnectionState, Elsewhere, IncomingCall, RingEnd,
};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Presence, UserId};
use yapp_protocol::http::RateLimitKind;

const T: Duration = support::PATIENCE;

async fn online(clients: &[&ClientHandle]) {
    let up = || async {
        clients
            .iter()
            .all(|c| c.connection() == ConnectionState::Online)
    };
    assert!(eventually(T, up).await);
}

/// The conversation between alice and bob, once bob's device has it too.
async fn conversation(alice: &ClientHandle, bob: &ClientHandle, with: UserId) -> ChannelId {
    let dm = alice.open_direct(&[with]).await.unwrap();
    let known = || async { bob.directs().unwrap().iter().any(|d| d.id == dm) };
    assert!(eventually(T, known).await);
    dm
}

fn ringing(c: &ClientHandle) -> Vec<(ChannelId, UserId)> {
    c.incoming_calls()
        .iter()
        .map(|IncomingCall { channel, from, .. }| (*channel, *from))
        .collect()
}

/// The next `RingChanged` for `channel`, skipping other events.
async fn ring_event(
    events: &mut tokio::sync::broadcast::Receiver<ClientEvent>,
    channel: ChannelId,
) -> Option<RingEnd> {
    let wait = async {
        loop {
            if let ClientEvent::RingChanged { channel_id, ended } = events.recv().await.unwrap()
                && channel_id == channel
            {
                return ended;
            }
        }
    };
    tokio::time::timeout(T, wait).await.expect("a ring event")
}

fn records(c: &ClientHandle, channel: ChannelId) -> Vec<MessageView> {
    let Ok(view) = c.open_channel(channel) else {
        return Vec::new();
    };
    let rows = view.rows(0..view.len()).unwrap();
    rows.into_iter().filter(|m| m.call.is_some()).collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_rings_the_other_person_and_answering_joins_it(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let dm = conversation(&alice, &bob, env.s.bob).await;
    let mut bob_events = bob.events();

    alice.join_voice(dm).await.unwrap();
    assert_eq!(ring_event(&mut bob_events, dm).await, None, "rung");
    assert_eq!(ringing(&bob), vec![(dm, env.s.alice)]);
    assert!(ringing(&alice).is_empty(), "the caller isn't rung");
    let in_call = || async { bob.voice_in(dm).len() == 1 };
    assert!(eventually(T, in_call).await, "bob sees alice in the call");

    // Answering is joining the conversation's call, from this device.
    bob.join_voice(dm).await.unwrap();
    assert_eq!(bob.voice_here(), Some(dm));
    assert_eq!(
        ring_event(&mut bob_events, dm).await,
        Some(RingEnd::AnsweredHere)
    );
    assert!(ringing(&bob).is_empty());

    alice.leave_voice().await.unwrap();
    bob.leave_voice().await.unwrap();
    let recorded = || async { records(&bob, dm).len() == 1 };
    assert!(eventually(T, recorded).await, "the call is recorded");
    let record = &records(&bob, dm)[0];
    assert_eq!(record.author.id, env.s.alice);
    assert!(!record.call.unwrap().missed);
    assert!(
        bob.search("Call", 10).unwrap().is_empty(),
        "records aren't found by searching"
    );
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn declining_on_one_device_stops_the_ring_on_the_others(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let laptop = env.client("bob").await;
    let desktop = ClientHandle::login(env.config(env.origin(), "bob-desktop"), "bob", PW, None)
        .await
        .unwrap();
    online(&[&alice, &laptop, &desktop]).await;
    let dm = conversation(&alice, &laptop, env.s.bob).await;
    let mut laptop_events = laptop.events();

    alice.join_voice(dm).await.unwrap();
    let both = || async { ringing(&laptop).len() == 1 && ringing(&desktop).len() == 1 };
    assert!(eventually(T, both).await, "rung on every device");
    assert_eq!(ring_event(&mut laptop_events, dm).await, None);

    desktop.decline_call(dm).await.unwrap();
    assert!(ringing(&desktop).is_empty(), "at once where declined");
    assert_eq!(
        ring_event(&mut laptop_events, dm).await,
        Some(RingEnd::Declined)
    );
    assert!(ringing(&laptop).is_empty());
    assert_eq!(alice.voice_here(), Some(dm), "alice's call goes on");
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_unanswered_call_stops_ringing_and_is_recorded_missed(pool: PgPool) {
    let config = yapp_server::app::Config {
        ring_timeout: Duration::from_millis(400),
        ..support::server_config()
    };
    let mut env = Env::with_config(pool, config).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let dm = conversation(&alice, &bob, env.s.bob).await;
    let mut bob_events = bob.events();

    alice.join_voice(dm).await.unwrap();
    assert_eq!(ring_event(&mut bob_events, dm).await, None);
    assert_eq!(
        ring_event(&mut bob_events, dm).await,
        Some(RingEnd::TimedOut)
    );
    alice.leave_voice().await.unwrap();
    let recorded = || async { records(&bob, dm).len() == 1 };
    assert!(eventually(T, recorded).await);
    assert!(records(&bob, dm)[0].call.unwrap().missed);
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reconnect_keeps_a_ring_going_without_a_flicker(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let dm = conversation(&alice, &bob, env.s.bob).await;
    let mut bob_events = bob.events();
    alice.join_voice(dm).await.unwrap();
    assert_eq!(ring_event(&mut bob_events, dm).await, None);

    // The server closes bob's connection (his access changed); he reconnects.
    let server = env.srv.as_ref().unwrap().state();
    server.hub.access_changed(&[env.s.bob]);
    let back = tokio::time::timeout(T, async {
        loop {
            match bob_events.recv().await.unwrap() {
                ClientEvent::RingChanged { channel_id, ended } if channel_id == dm => {
                    panic!("the ring flickered: {ended:?}");
                }
                ClientEvent::Renewed => break,
                _ => {}
            }
        }
    });
    back.await.expect("back online");
    // The connection's ring list has arrived by now or is about to: give it a moment.
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(event) = bob_events.try_recv() {
        assert!(
            !matches!(event, ClientEvent::RingChanged { .. }),
            "{event:?}"
        );
    }
    assert_eq!(ringing(&bob), vec![(dm, env.s.alice)], "still ringing");
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_decline_the_server_refuses_keeps_ringing(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let dm = conversation(&alice, &bob, env.s.bob).await;
    alice.join_voice(dm).await.unwrap();
    let rung = || async { ringing(&bob).len() == 1 };
    assert!(eventually(T, rung).await);

    // The server won't take it (bob is no longer in the conversation, unannounced).
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(dm.as_uuid())
        .bind(env.s.bob.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
    assert!(bob.decline_call(dm).await.is_err());
    assert_eq!(
        ringing(&bob),
        vec![(dm, env.s.alice)],
        "this device rings on, as the others do"
    );
    env.stop_server().await;
}

/// Waits for the next `DeclinesChanged` for `channel`, skipping other events.
async fn declines_event(
    events: &mut tokio::sync::broadcast::Receiver<ClientEvent>,
    channel: ChannelId,
) {
    let wait = async {
        loop {
            if let ClientEvent::DeclinesChanged { channel_id } = events.recv().await.unwrap()
                && channel_id == channel
            {
                return;
            }
        }
    };
    tokio::time::timeout(T, wait)
        .await
        .expect("a declines event");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_caller_learns_who_declined_until_the_call_ends(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let dm = conversation(&alice, &bob, env.s.bob).await;
    let mut alice_events = alice.events();
    alice.join_voice(dm).await.unwrap();
    let rung = || async { ringing(&bob).len() == 1 };
    assert!(eventually(T, rung).await);
    assert!(alice.declined_in(dm).is_empty());

    bob.decline_call(dm).await.unwrap();
    declines_event(&mut alice_events, dm).await;
    assert_eq!(alice.declined_in(dm), vec![env.s.bob]);
    assert!(bob.declined_in(dm).is_empty(), "told to those in the call");

    // The call ends: who declined it goes with it.
    alice.leave_voice().await.unwrap();
    declines_event(&mut alice_events, dm).await;
    assert!(alice.declined_in(dm).is_empty());
    env.stop_server().await;
}

/// alice, bob and carol's group (carol joins alice and bob's workspace), once all three
/// have it, with alice's call going and bob and carol rung.
async fn group_call(env: &Env) -> (ClientHandle, ClientHandle, ClientHandle, ChannelId) {
    yapp_server::testing::add_member(&env.pool, env.s.ws_a, env.s.carol, "member").await;
    let (alice, bob, carol) = (
        env.client("alice").await,
        env.client("bob").await,
        env.client("carol").await,
    );
    online(&[&alice, &bob, &carol]).await;
    let group = alice.open_direct(&[env.s.bob, env.s.carol]).await.unwrap();
    let known = || async {
        [&bob, &carol]
            .iter()
            .all(|c| c.directs().unwrap().iter().any(|d| d.id == group))
    };
    assert!(eventually(T, known).await);
    alice.join_voice(group).await.unwrap();
    let rung = || async { ringing(&bob).len() == 1 && ringing(&carol).len() == 1 };
    assert!(eventually(T, rung).await);
    (alice, bob, carol, group)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn you_dont_see_someone_you_blocked_decline(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob, carol, group) = group_call(&env).await;
    carol.block(env.s.bob).await.unwrap();
    carol.join_voice(group).await.unwrap();
    let (mut alice_events, mut carol_events) = (alice.events(), carol.events());

    bob.decline_call(group).await.unwrap();
    declines_event(&mut alice_events, group).await;
    declines_event(&mut carol_events, group).await;
    assert_eq!(alice.declined_in(group), vec![env.s.bob]);
    assert!(carol.declined_in(group).is_empty(), "carol blocked bob");
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn leaving_a_call_others_stay_in_forgets_who_declined_it(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob, carol, group) = group_call(&env).await;
    carol.join_voice(group).await.unwrap();
    let (mut alice_events, mut carol_events) = (alice.events(), carol.events());
    bob.decline_call(group).await.unwrap();
    declines_event(&mut alice_events, group).await;
    declines_event(&mut carol_events, group).await;
    assert_eq!(carol.declined_in(group), vec![env.s.bob]);

    carol.leave_voice().await.unwrap();
    assert!(
        carol.declined_in(group).is_empty(),
        "someone joining later isn't told either"
    );
    assert_eq!(
        alice.declined_in(group),
        vec![env.s.bob],
        "alice is still in it"
    );
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_outage_forgets_who_declined_and_a_renewal_doesnt(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let proxy = support::proxy::FaultProxy::start(env.addr).await;
    let (alice, bob) = (
        env.client_via(&proxy, "alice").await,
        env.client("bob").await,
    );
    online(&[&alice, &bob]).await;
    let dm = conversation(&alice, &bob, env.s.bob).await;
    let mut alice_events = alice.events();
    alice.join_voice(dm).await.unwrap();
    let rung = || async { ringing(&bob).len() == 1 };
    assert!(eventually(T, rung).await);
    bob.decline_call(dm).await.unwrap();
    declines_event(&mut alice_events, dm).await;
    assert_eq!(alice.declined_in(dm), vec![env.s.bob]);

    // The server has alice connect afresh (her access changed): the call goes on as it was.
    let server = env.srv.as_ref().unwrap().state();
    server.hub.access_changed(&[env.s.alice]);
    let renewed = async { while alice_events.recv().await.unwrap() != ClientEvent::Renewed {} };
    tokio::time::timeout(T, renewed).await.expect("renewed");
    assert_eq!(alice.declined_in(dm), vec![env.s.bob]);

    // She loses the server. It doesn't say again who declined, so what she held may be out
    // of date: it goes.
    cut_off(&proxy, &alice).await;
    declines_event(&mut alice_events, dm).await;
    assert!(alice.declined_in(dm).is_empty());
    proxy.set_accepting(true);
    back_online(&[&alice]).await;
    assert_eq!(alice.voice_here(), Some(dm), "still in the call");
    env.stop_server().await;
}

/// A server that leaves nobody in peace between rings, for what isn't about that.
fn no_rests() -> yapp_server::app::Config {
    yapp_server::app::Config {
        ring_rests: yapp_server::calls::RingRests {
            unanswered: [Duration::ZERO; 3],
            declined: Duration::ZERO,
        },
        ..support::server_config()
    }
}

fn rung_again(c: &ClientHandle, channel: ChannelId) -> Vec<UserId> {
    let rung = c.rung_again_in(channel).into_iter();
    rung.map(|(user, _)| user).collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn ringing_someone_again_takes_back_their_decline_until_they_come(pool: PgPool) {
    let mut env = Env::with_config(pool, no_rests()).await;
    let (alice, bob, carol, group) = group_call(&env).await;
    carol.join_voice(group).await.unwrap();
    let there = || async { alice.voice_in(group).len() == 2 };
    assert!(eventually(T, there).await);
    let bob_id = env.s.bob;
    bob.decline_call(group).await.unwrap();
    let declined = || async { alice.declined_in(group) == [bob_id] };
    assert!(eventually(T, declined).await);

    assert!(carol.server_rings_again());
    carol.ring_again(group, bob_id).await.unwrap();
    for c in [&alice, &carol] {
        let shown = || async { rung_again(c, group) == [bob_id] };
        assert!(eventually(T, shown).await, "everyone in the call sees it");
        assert!(c.declined_in(group).is_empty(), "the last word counts");
        assert!(c.in_peace_until(group, bob_id).is_some());
    }
    let rung = || async { ringing(&bob) == [(group, env.s.carol)] };
    assert!(eventually(T, rung).await, "by whoever rang him");

    bob.join_voice(group).await.unwrap();
    let gone = || async { rung_again(&alice, group).is_empty() };
    assert!(eventually(T, gone).await, "he came");
    assert_eq!(alice.in_peace_until(group, bob_id), None);
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn ringing_again_too_soon_says_how_long_and_an_older_server_isnt_asked(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, _bob, _carol, group) = group_call(&env).await;
    let bob_id = env.s.bob;
    match alice.ring_again(group, bob_id).await {
        Err(ClientError::RateLimited {
            limit: Some(RateLimitKind::Rings),
            retry_after_s: 31..=40,
        }) => {}
        other => panic!("it still rings him: {other:?}"),
    }
    assert!(rung_again(&alice, group).is_empty());

    alice.pretend_rings_again(false);
    let asked = alice.ring_again(group, bob_id).await;
    assert!(
        matches!(asked, Err(ClientError::ServerOutdated)),
        "{asked:?}"
    );
    env.stop_server().await;
}

/// Someone who may not ring them is told as if they had been, and nothing rings.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_block_shows_nothing_when_someone_is_rung_again(pool: PgPool) {
    let mut env = Env::with_config(pool, no_rests()).await;
    let (alice, bob, carol, group) = group_call(&env).await;
    carol.join_voice(group).await.unwrap();
    let bob_id = env.s.bob;
    bob.decline_call(group).await.unwrap();
    bob.block(env.s.alice).await.unwrap();
    let there = || async { alice.voice_in(group).len() == 2 };
    assert!(eventually(T, there).await);

    alice.ring_again(group, bob_id).await.unwrap();
    for c in [&alice, &carol] {
        let shown = || async { rung_again(c, group) == [bob_id] };
        assert!(eventually(T, shown).await);
    }
    assert!(ringing(&bob).is_empty(), "he blocked alice");

    // And alice, who blocks him too, sees nothing more of him.
    alice.block(bob_id).await.unwrap();
    assert!(rung_again(&alice, group).is_empty());
    env.stop_server().await;
}

/// Someone invisible is where someone gone is, and someone you can't see in a call is in none.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn where_someone_is_says_no_more_than_you_see_of_them_anyway(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob, carol, group) = group_call(&env).await;
    let (bob_id, carol_id) = (env.s.bob, env.s.carol);
    let shown = |user| alice.elsewhere(user, group);
    let all_there = || async { shown(bob_id).is_none() && shown(carol_id).is_none() };
    assert!(eventually(T, all_there).await, "both online, in no call");

    // bob and carol talk to each other: alice, who isn't in that conversation, hears nothing
    // of it.
    let theirs = bob.open_direct(&[carol_id]).await.unwrap();
    bob.join_voice(theirs).await.unwrap();
    let they_know = || async { carol.voice_channel_of(bob_id) == Some(theirs) };
    assert!(eventually(T, they_know).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        shown(bob_id),
        None,
        "nothing is said of a call she can't see"
    );

    // In a room she can read she sees him anyway: that he's in a call, and here not which.
    let open = (ChannelKind::Public, ChannelMedium::Voice);
    let lounge = alice.create_channel(env.s.ws_a, "lounge", open.0, open.1);
    let lounge = lounge.await.unwrap();
    let known = || async { bob.join_voice(lounge).await.is_ok() };
    assert!(eventually(T, known).await);
    let in_a_call = || async { shown(bob_id) == Some(Elsewhere::InAnotherCall) };
    assert!(eventually(T, in_a_call).await);
    bob.leave_voice().await.unwrap();
    let back = || async { shown(bob_id).is_none() };
    assert!(eventually(T, back).await);

    // bob goes invisible, carol goes: there's no telling which is which.
    bob.set_presence(Presence::Invisible).await.unwrap();
    carol.shutdown().await;
    let both_gone =
        || async { shown(bob_id) == Some(Elsewhere::Offline) && shown(bob_id) == shown(carol_id) };
    assert!(eventually(T, both_gone).await);
    env.stop_server().await;
}

/// Whoever blocked whom, it's what their status says: offline, as for someone who is gone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_block_either_way_is_offline_as_everywhere(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob, _carol, group) = group_call(&env).await;
    let (bob_id, carol_id) = (env.s.bob, env.s.carol);
    let there = || async {
        [bob_id, carol_id]
            .iter()
            .all(|user| alice.elsewhere(*user, group).is_none())
    };
    assert!(eventually(T, there).await);
    bob.block(env.s.alice).await.unwrap();
    alice.block(carol_id).await.unwrap();
    let gone = || async {
        [bob_id, carol_id]
            .iter()
            .all(|user| alice.elsewhere(*user, group) == Some(Elsewhere::Offline))
    };
    assert!(eventually(T, gone).await);
    env.stop_server().await;
}

/// Without the server everyone would seem to be offline: nothing is said instead.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_outage_calls_nobody_offline(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let proxy = support::proxy::FaultProxy::start(env.addr).await;
    let (alice, bob) = (
        env.client_via(&proxy, "alice").await,
        env.client("bob").await,
    );
    online(&[&alice, &bob]).await;
    let dm = conversation(&alice, &bob, env.s.bob).await;
    alice.join_voice(dm).await.unwrap();
    bob.shutdown().await;
    let bob = env.s.bob;
    let gone = || async { alice.elsewhere(bob, dm) == Some(Elsewhere::Offline) };
    assert!(eventually(T, gone).await);
    cut_off(&proxy, &alice).await;
    assert_eq!(alice.elsewhere(bob, dm), None);
    env.stop_server().await;
}
