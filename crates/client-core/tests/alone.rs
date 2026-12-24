//! You leave a call by yourself once you're alone in it, as the server and others see it.
//! When exactly is the clock's own business (its tests are in `src/alone.rs`); here the
//! times are short, and what matters is what stops it, what starts it and what follows.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, back_online, cut_off, eventually};
use url::Url;
use yapp_client_core::{AloneBecause, AloneTimes, ClientConfig, ClientHandle, LeftAlone};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium};

const T: Duration = Duration::from_secs(10);

/// Two seconds once the others have left, the last of them told.
const SOON: AloneTimes = AloneTimes {
    others_left: Duration::from_secs(2),
    nobody_came: Duration::from_secs(120),
    told_for: Duration::from_secs(1),
};

/// Well past [`SOON`], for what isn't to happen.
const PAST: Duration = Duration::from_secs(4);

async fn device(env: &Env, origin: Url, user: &str, alone: AloneTimes) -> ClientHandle {
    let config = ClientConfig {
        alone,
        ..env.config(origin, user)
    };
    let client = ClientHandle::login(config, user, PW, None).await.unwrap();
    back_online(&[&client]).await;
    client
}

async fn alice_and_bob(env: &Env, alone: AloneTimes) -> (ClientHandle, ClientHandle) {
    let alice = device(env, env.origin(), "alice", alone).await;
    let bob = device(env, env.origin(), "bob", AloneTimes::default()).await;
    (alice, bob)
}

async fn lounge(env: &Env, c: &ClientHandle) -> ChannelId {
    let (public, voice) = (ChannelKind::Public, ChannelMedium::Voice);
    c.create_channel(env.s.ws_a, "lounge", public, voice)
        .await
        .unwrap()
}

/// `who` joins, once the channel has reached them, and `sees` them there.
async fn joins(who: &ClientHandle, room: ChannelId, sees: &ClientHandle) {
    assert!(eventually(T, || async { who.join_voice(room).await.is_ok() }).await);
    let there = || async { sees.voice_channel_of(who.user_id()) == Some(room) };
    assert!(eventually(T, there).await, "seen in the room");
}

async fn told(c: &ClientHandle) {
    assert!(eventually(T, || async { c.leaving_alone().is_some() }).await);
}

async fn leaves(c: &ClientHandle) {
    assert!(eventually(T, || async { c.voice_here().is_none() }).await);
}

/// The others go and you follow, in `room`.
async fn left_by_the_others(alice: &ClientHandle, bob: &ClientHandle, room: ChannelId) {
    alice.join_voice(room).await.unwrap();
    joins(bob, room, alice).await;
    tokio::time::sleep(PAST).await;
    assert_eq!(alice.voice_here(), Some(room), "not alone");
    assert_eq!(alice.leaving_alone(), None);

    bob.leave_voice().await.unwrap();
    told(alice).await;
    assert_eq!(alice.voice_here(), Some(room), "told first");
    leaves(alice).await;
    let left = LeftAlone {
        channel: room,
        because: AloneBecause::OthersLeft,
    };
    assert_eq!(alice.left_alone(), Some(left));
    assert_eq!(alice.leaving_alone(), None);
    let gone = || async { bob.voice_in(room).is_empty() };
    assert!(eventually(T, gone).await, "the server and others know");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn when_the_others_have_left_a_room_you_follow(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = alice_and_bob(&env, SOON).await;
    let room = lounge(&env, &alice).await;
    left_by_the_others(&alice, &bob, room).await;

    // It's said until you've seen it, and nothing brings you back.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(alice.left_alone().is_some());
    alice.seen_left_alone();
    assert_eq!(alice.left_alone(), None);
    assert_eq!(alice.voice_here(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn and_so_in_a_conversations_call(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let (alice, bob) = alice_and_bob(&env, SOON).await;
    let dm = alice.open_direct(&[env.s.bob]).await.unwrap();
    left_by_the_others(&alice, &bob, dm).await;
    alice.join_voice(dm).await.unwrap();
    assert!(
        eventually(T, || async { alice.left_alone().is_none() }).await,
        "in a call again, it's no news"
    );
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn staying_holds_until_someone_has_come_and_gone(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = alice_and_bob(&env, SOON).await;
    let room = lounge(&env, &alice).await;
    alice.join_voice(room).await.unwrap();
    // You came first: this takes longer than when they've left.
    tokio::time::sleep(PAST).await;
    assert_eq!(alice.voice_here(), Some(room));
    assert_eq!(alice.leaving_alone(), None);

    joins(&bob, room, &alice).await;
    bob.leave_voice().await.unwrap();
    told(&alice).await;
    alice.stay_alone();
    assert_eq!(alice.leaving_alone(), None, "at once");
    tokio::time::sleep(PAST).await;
    assert_eq!(alice.voice_here(), Some(room), "you stayed");
    assert_eq!(alice.leaving_alone(), None);

    joins(&bob, room, &alice).await;
    bob.leave_voice().await.unwrap();
    leaves(&alice).await;
}

/// Someone whose connection drops keeps their seat a while: they haven't left.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_dropped_connection_is_nobody_leaving(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let alice = device(&env, env.origin(), "alice", SOON).await;
    let through = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let bob = device(&env, through, "bob", AloneTimes::default()).await;
    let room = lounge(&env, &alice).await;
    alice.join_voice(room).await.unwrap();
    joins(&bob, room, &alice).await;

    cut_off(&proxy, &bob).await;
    tokio::time::sleep(PAST).await;
    assert_eq!(alice.voice_here(), Some(room));
    assert_eq!(alice.leaving_alone(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn while_youre_offline_you_stay_and_are_told_again_once_back(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let times = AloneTimes {
        told_for: Duration::from_millis(1_900),
        ..SOON
    };
    let through = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let alice = device(&env, through, "alice", times).await;
    let bob = device(&env, env.origin(), "bob", AloneTimes::default()).await;
    let room = lounge(&env, &alice).await;
    alice.join_voice(room).await.unwrap();
    joins(&bob, room, &alice).await;
    bob.leave_voice().await.unwrap();
    told(&alice).await;

    cut_off(&proxy, &alice).await;
    let quiet = || async { alice.leaving_alone().is_none() };
    assert!(eventually(T, quiet).await, "not told while offline");
    tokio::time::sleep(PAST).await;
    assert_eq!(alice.voice_here(), Some(room), "nor out");
    proxy.set_accepting(true);
    back_online(&[&alice]).await;
    told(&alice).await;
    leaves(&alice).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn turned_off_you_stay_and_that_is_kept(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = alice_and_bob(&env, SOON).await;
    assert!(alice.leaves_when_alone(), "on from the start");
    alice.set_leaves_when_alone(false).await.unwrap();
    let room = lounge(&env, &alice).await;
    alice.join_voice(room).await.unwrap();
    joins(&bob, room, &alice).await;
    bob.leave_voice().await.unwrap();
    tokio::time::sleep(PAST).await;
    assert_eq!(alice.voice_here(), Some(room));

    alice.set_leaves_when_alone(true).await.unwrap();
    leaves(&alice).await;
    alice.set_leaves_when_alone(false).await.unwrap();
    alice.shutdown().await;
    let config = env.config(env.origin(), "alice");
    let again = ClientHandle::restore(config).await.unwrap().unwrap();
    assert!(!again.leaves_when_alone());
    assert_eq!(again.left_alone(), None);
}

/// Closing the app doesn't wait for the clock, whatever that is doing.
async fn closes(c: ClientHandle, while_: &str) {
    let closed = tokio::time::timeout(Duration::from_secs(5), c.shutdown()).await;
    assert!(closed.is_ok(), "still not closed: {while_}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_app_closes_whatever_the_clock_does(pool: PgPool) {
    let env = Env::new(pool).await;
    let usual = AloneTimes::default();
    let alice = device(&env, env.origin(), "alice", usual).await;
    let room = lounge(&env, &alice).await;
    closes(alice, "in no call").await;

    let alice = device(&env, env.origin(), "alice", usual).await;
    alice.join_voice(room).await.unwrap();
    assert_eq!(alice.leaving_alone(), None);
    closes(alice, "alone, and not told yet").await;

    let told_at_once = AloneTimes {
        nobody_came: usual.told_for,
        ..usual
    };
    let alice = device(&env, env.origin(), "alice", told_at_once).await;
    alice.join_voice(room).await.unwrap();
    told(&alice).await;
    closes(alice, "told").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_app_closes_while_a_slow_server_is_told_that_you_left(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let through = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let soon = AloneTimes {
        nobody_came: SOON.others_left,
        ..SOON
    };
    let alice = device(&env, through, "alice", soon).await;
    let room = lounge(&env, &alice).await;
    alice.join_voice(room).await.unwrap();
    told(&alice).await;
    proxy.set_blackhole_downstream(true);
    leaves(&alice).await;
    closes(alice, "the server doesn't answer").await;
}
