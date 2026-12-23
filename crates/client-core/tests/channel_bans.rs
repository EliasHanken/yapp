//! Keeping someone out of one channel in the app's core (`channel.bans.v1`), against the
//! real server: it goes from the person's lists and device at once, they're told where
//! and until when, and letting them back in brings it back, messages and all.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::ChannelId;

const SOON: Duration = Duration::from_secs(10);

async fn online(c: &ClientHandle) {
    let on = eventually(SOON, || async { c.connection() == ConnectionState::Online });
    assert!(on.await);
}

fn lists(c: &ClientHandle, channel: ChannelId) -> bool {
    let all = c.workspaces().unwrap();
    all.iter()
        .any(|w| w.channels.iter().any(|ch| ch.id == channel))
}

fn holds(c: &ClientHandle, channel: ChannelId, text: &str) -> bool {
    let Ok(view) = c.open_channel(channel) else {
        return false;
    };
    let rows = view.rows(0..view.len()).unwrap();
    rows.iter().any(|m| m.body == text)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn being_kept_out_takes_it_from_the_device_until_youre_let_back_in(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (here, id) = (env.s.a_general, bob.user_id());
    assert!(alice.server_has_channel_bans());
    alice.send_message(here, "zebra").await.unwrap();
    assert!(eventually(SOON, || async { holds(&bob, here, "zebra") }).await);
    assert_eq!(bob.kept_out(here), None);
    assert!(matches!(
        bob.keep_out(here, alice.user_id(), None, "").await,
        Err(ClientError::Forbidden)
    ));

    alice.keep_out(here, id, Some(60), "spam").await.unwrap();
    assert!(eventually(SOON, || async { !lists(&bob, here) }).await);
    let kept = bob.kept_out(here).expect("he's told");
    assert!(kept.until.is_some());
    assert!(!holds(&bob, here, "zebra"), "nor on his device");
    assert_eq!(bob.connection(), ConnectionState::Online);
    let [ban] = &alice.channel_bans(here).await.unwrap()[..] else {
        panic!("one")
    };
    assert_eq!((ban.user.id, ban.reason.as_str()), (id, "spam"));

    alice.send_message(here, "meanwhile").await.unwrap();
    alice.let_back_in(here, id).await.unwrap();
    assert!(eventually(SOON, || async { lists(&bob, here) }).await);
    assert_eq!(bob.kept_out(here), None);
    assert!(alice.channel_bans(here).await.unwrap().is_empty());
    bob.load_older(here).await.unwrap();
    let caught_up = || async { holds(&bob, here, "zebra") && holds(&bob, here, "meanwhile") };
    assert!(eventually(SOON, caught_up).await, "what he missed too");
    alice.send_message(here, "welcome back").await.unwrap();
    assert!(eventually(SOON, || async { holds(&bob, here, "welcome back") }).await);
}
