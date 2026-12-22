//! What a connection catches up on: `caught_up_to` marks, per channel, the newest
//! message the server had when the connection came online. Notifications use it so the
//! backlog isn't news, without comparing clocks.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually};
use url::Url;
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, Seq};

const T: Duration = Duration::from_secs(5);

/// The newest of others' messages `c` holds in `ch`, and what it says.
fn newest(c: &ClientHandle, ch: ChannelId) -> Option<(Seq, String)> {
    let m = c.others_messages_after(ch, Seq::ZERO, 1).ok()?.pop()?;
    Some((m.seq?, m.body))
}

async fn holds(c: &ClientHandle, ch: ChannelId, body: &str) -> Seq {
    let found = || async { newest(c, ch).is_some_and(|(_, b)| b == body) };
    assert!(eventually(T, found).await, "{body}");
    newest(c, ch).unwrap().0
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_backlog_is_up_to_the_mark_and_live_messages_are_past_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let alice = env.client("alice").await;
    let bob = ClientHandle::login(env.config(via_proxy, "bob"), "bob", PW, None)
        .await
        .unwrap();
    // Both online, so each has its channel list: alice sending before hers has synced
    // fails with UnknownChannel (a Windows run on #195).
    let online = || async {
        [&alice, &bob]
            .iter()
            .all(|c| c.connection() == ConnectionState::Online)
    };
    assert!(eventually(T, online).await);
    let ch = env.s.a_general;

    proxy.set_accepting(false);
    proxy.cut_all().await;
    let offline = || async { matches!(bob.connection(), ConnectionState::Offline { .. }) };
    assert!(eventually(T, offline).await);
    alice.send_message(ch, "missed one").await.unwrap();
    alice.send_message(ch, "missed two").await.unwrap();
    // Wait for the server to have both.
    let sent = || async {
        (alice.open_channel(ch).unwrap().rows(0..10).unwrap().iter())
            .filter(|m| m.seq.is_some())
            .count()
            >= 2
    };
    assert!(eventually(T, sent).await);

    proxy.set_accepting(true);
    assert!(eventually(T, online).await);
    let missed = holds(&bob, ch, "missed two").await;
    let mark = bob.caught_up_to().get(&ch).copied();
    assert!(
        mark >= Some(missed),
        "the backlog is under the mark: {mark:?}"
    );

    alice.send_message(ch, "live").await.unwrap();
    let live = holds(&bob, ch, "live").await;
    assert!(Some(live) > mark, "a live message is past it");
}
