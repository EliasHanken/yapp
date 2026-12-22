//! Reactions from the client (M1.5 slice 1): at once on your device, live elsewhere,
//! yours marked on all your devices, kept in the cache.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, MessageId, ReactionEmoji};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// (emoji, count, me) on the channel's last message.
fn reactions(c: &ClientHandle, ch: ChannelId) -> Vec<(String, u32, bool)> {
    let Ok(v) = c.open_channel(ch) else {
        return Vec::new();
    };
    if v.is_empty() {
        return Vec::new();
    }
    let last = v.rows(v.len() - 1..v.len()).unwrap().pop().unwrap();
    last.reactions
        .iter()
        .map(|r| (r.emoji.to_string(), r.count, r.me))
        .collect()
}

fn last_id(c: &ClientHandle, ch: ChannelId) -> Option<MessageId> {
    let v = c.open_channel(ch).ok()?;
    let n = v.len();
    (n > 0).then(|| v.rows(n - 1..n).unwrap()[0].id).flatten()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reaction_shows_at_once_here_live_elsewhere_and_marked_on_your_other_device(
    pool: PgPool,
) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let alice_laptop =
        ClientHandle::login(env.config(env.origin(), "alice-laptop"), "alice", PW, None)
            .await
            .unwrap();
    for c in [&alice, &bob, &alice_laptop] {
        online(c).await;
    }
    let ch = env.s.a_general;
    bob.send_message(ch, "pizza?").await.unwrap();
    let id = || async { last_id(&alice, ch).is_some() && last_id(&alice_laptop, ch).is_some() };
    assert!(eventually(T, id).await);
    let m = last_id(&alice, ch).unwrap();
    let yes = ReactionEmoji::parse("🍕").unwrap();

    alice.react(ch, m, &yes, true).await.unwrap();
    let pizza = |me| vec![("🍕".to_string(), 1, me)];
    assert_eq!(reactions(&alice, ch), pizza(true), "at once");
    assert!(eventually(T, || async { reactions(&bob, ch) == pizza(false) }).await);
    assert!(
        eventually(T, || async { reactions(&alice_laptop, ch) == pizza(true) }).await,
        "your other device marks it yours"
    );

    alice.react(ch, m, &yes, false).await.unwrap();
    assert!(reactions(&alice, ch).is_empty());
    assert!(eventually(T, || async { reactions(&bob, ch).is_empty() }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn reactions_missed_while_offline_arrive_on_reconnecting(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let alice = env.client_via(&proxy, "alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice.send_message(ch, "movie night").await.unwrap();
    // bob can see it before alice's own copy has its server id (the broadcast can beat
    // the answer to her send), so wait for both.
    let id = || async { last_id(&bob, ch).is_some() && last_id(&alice, ch).is_some() };
    assert!(eventually(T, id).await);
    let m = last_id(&alice, ch).unwrap();
    bob.react(ch, m, &ReactionEmoji::parse("🎬").unwrap(), true)
        .await
        .unwrap();
    assert!(eventually(T, || async { !reactions(&alice, ch).is_empty() }).await);

    // alice's device goes away; bob adds another meanwhile, and she comes back.
    support::cut_off(&proxy, &alice).await;
    bob.react(ch, m, &ReactionEmoji::parse("🍿").unwrap(), true)
        .await
        .unwrap();
    proxy.set_accepting(true);
    support::back_online(&[&alice]).await;
    let both = vec![("🎬".to_string(), 1, false), ("🍿".to_string(), 1, false)];
    assert!(
        eventually(T, || async { reactions(&alice, ch) == both }).await,
        "{:?}",
        reactions(&alice, ch)
    );
}
