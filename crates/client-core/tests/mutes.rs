//! Muting from the client: shown at once, and on your other devices without
//! reconnecting.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, eventually};
use yapp_client_core::{ClientHandle, ConnectionState, InboxKey};
use yapp_domain::ChannelId;

const T: Duration = support::PATIENCE;

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn muted(c: &ClientHandle, ch: ChannelId) -> Option<bool> {
    let channels = c.workspaces().unwrap().into_iter().flat_map(|w| w.channels);
    channels
        .map(|c| (c.id, c.muted))
        .chain(c.directs().unwrap().into_iter().map(|d| (d.id, d.muted)))
        .find(|(id, _)| *id == ch)
        .map(|(_, m)| m)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_reaches_your_other_devices(pool: PgPool) {
    let env = Env::new(pool).await;
    let laptop = env.client("bob").await;
    let desktop = ClientHandle::login(
        env.config(env.origin(), "bob-desktop"),
        "bob",
        support::PW,
        None,
    )
    .await
    .unwrap();
    online(&laptop).await;
    online(&desktop).await;
    let ch = env.s.a_general;
    laptop.set_muted(ch, true).await.unwrap();
    assert_eq!(muted(&laptop, ch), Some(true), "at once");
    assert!(eventually(T, || async { muted(&desktop, ch) == Some(true) }).await);
    laptop.set_muted(ch, false).await.unwrap();
    assert_eq!(muted(&laptop, ch), Some(false));
    assert!(eventually(T, || async { muted(&desktop, ch) == Some(false) }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn conversations_mute_too(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let dm = bob.open_direct(&[env.s.alice]).await.unwrap();
    bob.set_muted(dm, true).await.unwrap();
    assert_eq!(muted(&bob, dm), Some(true));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_for_a_while_says_when_it_ends(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    assert!(bob.server_has_timed_mute(), "this server mutes for a while");
    let ch = env.s.a_general;
    let before = time::OffsetDateTime::now_utc();
    bob.mute_for(ch, Some(Duration::from_secs(3600)))
        .await
        .unwrap();
    assert_eq!(muted(&bob, ch), Some(true), "at once");
    let until = muted_until(&bob, ch).expect("says when");
    assert!(until > before + time::Duration::minutes(59), "{until}");
    bob.mute_for(ch, None).await.unwrap();
    assert_eq!(muted(&bob, ch), Some(true));
    assert_eq!(muted_until(&bob, ch), None, "until unmuted, now");
}

fn muted_until(c: &ClientHandle, ch: ChannelId) -> Option<time::OffsetDateTime> {
    c.workspaces()
        .unwrap()
        .into_iter()
        .flat_map(|w| w.channels)
        .find(|c| c.id == ch)
        .and_then(|c| c.muted_until)
}

/// What only requests to mute have in them.
const MUTE: &str = "/mute";

/// Bob, through a proxy that can hold back what the server says.
async fn bob_behind_a_proxy(env: &Env) -> (FaultProxy, ClientHandle) {
    let proxy = FaultProxy::start(env.addr).await;
    let bob = env.client_via(&proxy, "bob").await;
    online(&bob).await;
    (proxy, bob)
}

async fn held(proxy: &FaultProxy, what: &str) {
    assert!(eventually(T, || proxy.holds_answer(what)).await, "answered");
}

/// #840: on the click, with its end, and back as it was if the server says no.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_shows_on_the_click_and_goes_back_if_its_refused(pool: PgPool) {
    let env = Env::new(pool).await;
    let (proxy, bob) = bob_behind_a_proxy(&env).await;
    let ch = env.s.a_general;
    // He's out, and this device hasn't heard.
    let out = sqlx::query("DELETE FROM memberships WHERE user_id = $1").bind(env.s.bob.as_uuid());
    out.execute(&env.pool).await.unwrap();
    proxy.hold_answers(Some(MUTE));
    let mutes = bob.mute_for(ch, Some(Duration::from_secs(3600)));
    assert_eq!(muted(&bob, ch), Some(true), "on the click");
    assert!(muted_until(&bob, ch).is_some(), "with its end");
    let release = async {
        held(&proxy, MUTE).await;
        assert_eq!(muted(&bob, ch), Some(true));
        proxy.hold_answers(None);
    };
    let (refused, ()) = tokio::join!(mutes, release);
    refused.unwrap_err();
    assert_eq!(muted(&bob, ch), Some(false), "it went back");
    assert_eq!(muted_until(&bob, ch), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muted_and_unmuted_quickly_it_ends_as_the_last_click(pool: PgPool) {
    let env = Env::new(pool).await;
    let (proxy, bob) = bob_behind_a_proxy(&env).await;
    let ch = env.s.a_general;
    proxy.hold_answers(Some(MUTE));
    let (on, off) = (bob.set_muted(ch, true), bob.set_muted(ch, false));
    assert_eq!(muted(&bob, ch), Some(false), "as the last click");
    let mut events = bob.events();
    let mut seen = Vec::new();
    let watch = async {
        while events.recv().await.is_ok() {
            seen.push(muted(&bob, ch));
        }
    };
    let release = async {
        held(&proxy, MUTE).await;
        proxy.hold_answers(None);
    };
    let clicks = async { tokio::join!(on, off, release) };
    tokio::select! {
        () = watch => unreachable!("it listens on"),
        (on, off, ()) = clicks => {
            on.unwrap();
            off.unwrap();
        }
    }
    assert!(seen.iter().all(|m| *m == Some(false)), "{seen:?}");
    let there = sqlx::query_scalar("SELECT count(*) FROM channel_mutes WHERE channel_id = $1");
    let there: i64 = there.bind(ch.as_uuid()).fetch_one(&env.pool).await.unwrap();
    assert_eq!(there, 0, "and at the server");
}

/// The server took it, and only reading the list again failed: that's no refusal.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_the_server_took_stays_if_the_list_cant_be_read_again(pool: PgPool) {
    let env = Env::new(pool).await;
    let (proxy, bob) = bob_behind_a_proxy(&env).await;
    let (ch, list) = (env.s.a_general, "GET /v1/workspaces HTTP");
    proxy.hold_answers(Some(list));
    let cut = async {
        held(&proxy, list).await;
        proxy.set_accepting(false);
        proxy.cut_all().await;
    };
    let (took, ()) = tokio::join!(bob.set_muted(ch, true), cut);
    took.unwrap();
    assert_eq!(muted(&bob, ch), Some(true));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn offline_a_mute_isnt_shown_and_says_why(pool: PgPool) {
    let env = Env::new(pool).await;
    let (proxy, bob) = bob_behind_a_proxy(&env).await;
    support::cut_off(&proxy, &bob).await;
    let mutes = bob.set_muted(env.s.a_general, true);
    assert_eq!(muted(&bob, env.s.a_general), Some(false));
    mutes.await.unwrap_err();
    assert_eq!(muted(&bob, env.s.a_general), Some(false));
}

/// A muted conversation isn't in For you, so its row goes and comes back with the mute.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_muted_conversation_leaves_for_you_on_the_click_and_is_back_if_its_refused(pool: PgPool) {
    let env = Env::new(pool).await;
    let (proxy, bob) = bob_behind_a_proxy(&env).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let dm = alice.open_direct(&[env.s.bob]).await.unwrap();
    alice.send_message(dm, "lunch?").await.unwrap();
    let row = InboxKey::Conversation(dm);
    let listed = || bob.inbox().new.iter().any(|r| r.key() == row);
    assert!(eventually(T, || async { listed() }).await, "it's unread");
    // The server can't keep a mute.
    let broken = sqlx::query("ALTER TABLE channel_mutes RENAME TO lost");
    broken.execute(&env.pool).await.unwrap();
    proxy.hold_answers(Some(MUTE));
    let mutes = bob.set_muted(dm, true);
    let release = async {
        let gone = eventually(T, || async { !listed() }).await;
        proxy.hold_answers(None);
        gone
    };
    let (refused, gone) = tokio::join!(mutes, release);
    refused.unwrap_err();
    assert!(gone, "before the server answered");
    assert!(eventually(T, || async { listed() }).await, "it went back");
}
