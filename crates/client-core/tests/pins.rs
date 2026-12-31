//! Pinned messages from the client: pin, list (from the server), unpin. A pin shows on the
//! click, and goes back if the server says no (#840).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, MessageId};

const T: Duration = support::PATIENCE;

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn pin_list_unpin(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = bob.send_message(ch, "the rules").await.unwrap();
    let id = || bob.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    let id = id().unwrap();

    assert!(
        bob.pin_message(ch, id, true).await.is_err(),
        "members don't pin"
    );
    alice.pin_message(ch, id, true).await.unwrap();
    let pinned = bob.pins(ch).await.unwrap();
    assert_eq!(
        pinned.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
        ["the rules"]
    );
    alice.pin_message(ch, id, false).await.unwrap();
    assert!(bob.pins(ch).await.unwrap().is_empty());
}

/// `name`, through a proxy that can hold back the answers, and a message of theirs.
async fn with_a_message(env: &Env, name: &str) -> (FaultProxy, ClientHandle, ChannelId, MessageId) {
    let proxy = FaultProxy::start(env.addr).await;
    let client = env.client_via(&proxy, name).await;
    online(&client).await;
    let ch = env.s.a_general;
    let key = client.send_message(ch, "the rules").await.unwrap();
    let id = || client.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    let id = id().unwrap();
    (proxy, client, ch, id)
}

/// What only a request to pin has in it.
const PINS_IT: &str = "PUT /v1/channels/";

async fn answered(proxy: &FaultProxy) {
    let held = || proxy.holds_answer(PINS_IT);
    assert!(eventually(T, held).await, "the server answered");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_may_not_pin_sees_it_go_back_but_not_what_others_pinned(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let (proxy, bob, ch, id) = with_a_message(&env, "bob").await;
    for pinned_by_alice in [false, true] {
        proxy.hold_answers(Some(PINS_IT));
        let pins = bob.pin_message(ch, id, true);
        assert!(bob.is_pinned(ch, id), "on the click");
        let meanwhile = async {
            answered(&proxy).await;
            if pinned_by_alice {
                alice.pin_message(ch, id, true).await.unwrap();
            }
            assert_eq!(!bob.pins(ch).await.unwrap().is_empty(), pinned_by_alice);
            assert!(bob.is_pinned(ch, id), "still on its way");
            proxy.hold_answers(None);
        };
        let (refused, ()) = tokio::join!(pins, meanwhile);
        refused.unwrap_err();
        assert_eq!(bob.is_pinned(ch, id), pinned_by_alice);
    }
}

/// On, off and on again before the first is answered. A list read before that doesn't have
/// it, and comes last.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn quick_clicks_end_as_the_last_one_and_an_older_list_takes_nothing_back(pool: PgPool) {
    let env = Env::new(pool).await;
    let (proxy, alice, ch, id) = with_a_message(&env, "alice").await;
    let list = "/pins ";
    proxy.hold_answers(Some(list));
    let clicks = async {
        assert!(eventually(T, || proxy.holds_answer(list)).await);
        let click = |on| alice.pin_message(ch, id, on);
        let (a, b, c) = tokio::join!(click(true), click(false), click(true));
        assert!(a.is_ok() && b.is_ok() && c.is_ok());
        assert!(alice.is_pinned(ch, id));
        proxy.hold_answers(None);
    };
    let (older, ()) = tokio::join!(alice.pins(ch), clicks);
    assert!(older.unwrap().is_empty(), "from before");
    assert!(alice.is_pinned(ch, id), "you pinned it since");
    assert_eq!(alice.pins(ch).await.unwrap().len(), 1);
    assert!(alice.is_pinned(ch, id));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn offline_nothing_looks_pinned_or_saved(pool: PgPool) {
    let env = Env::new(pool).await;
    let (proxy, alice, ch, id) = with_a_message(&env, "alice").await;
    support::cut_off(&proxy, &alice).await;
    let (pins, saves) = (
        alice.pin_message(ch, id, true),
        alice.save_message(ch, id, true),
    );
    assert!(!alice.is_pinned(ch, id) && !alice.is_saved(id));
    pins.await.unwrap_err();
    saves.await.unwrap_err();
    assert!(!alice.is_pinned(ch, id) && !alice.is_saved(id));
}
