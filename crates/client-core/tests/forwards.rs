//! Forwarding from the client (beta slice 9): a copy of a message, sent where you can
//! post, shows at once for you and live for others, marked with where it came from as
//! far as they may know.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::ChannelId;
use yapp_protocol::forward::ForwardedDto;

const T: Duration = Duration::from_secs(10);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn last(c: &ClientHandle, ch: ChannelId) -> Option<MessageView> {
    let view = c.open_channel(ch).ok()?;
    view.rows(0..view.len()).ok()?.pop()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_forward_shows_here_at_once_and_there_live_marked_with_its_source(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    assert!(alice.server_has_forward());
    let ch = env.s.a_general;
    let key = alice.send_message(ch, "worth a look").await.unwrap();
    let sent = || alice.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { sent().is_some() }).await);

    let dm = alice.open_direct(&[env.s.bob]).await.unwrap();
    alice.forward(ch, sent().unwrap(), dm).await.unwrap();
    let marked = Some(ForwardedDto {
        from: Some("general".into()),
    });
    let here = last(&alice, dm).expect("shown at once");
    assert_eq!(
        (here.body.as_str(), &here.forwarded),
        ("worth a look", &marked)
    );
    let arrived = || last(&bob, dm).is_some_and(|m| m.forwarded == marked);
    assert!(eventually(T, || async { arrived() }).await, "live for Bob");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn forwarding_where_you_cant_post_says_so(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = bob.send_message(ch, "hi").await.unwrap();
    let sent = || bob.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { sent().is_some() }).await);
    let refused = bob.forward(ch, sent().unwrap(), env.s.a_private).await;
    assert!(matches!(refused, Err(ClientError::NotFound)), "{refused:?}");
}

/// A forwarded copy repeats someone else's words: an `@name` in them was meant for the
/// original's readers, so the copy pings no one again (it's still unread).
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_forwarded_mention_is_no_new_mention(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = alice.send_message(ch, "@bob can you look?").await.unwrap();
    let sent = || alice.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { sent().is_some() }).await);
    let mentioned = || bob.mentions(10).map(|m| m.len()).unwrap_or_default();
    assert!(eventually(T, || async { mentioned() == 1 }).await);

    // Forwarded where Bob reads it: one more unread, no more mentions.
    alice.forward(ch, sent().unwrap(), ch).await.unwrap();
    let badge = || {
        let held = (bob.workspaces().ok()?.into_iter())
            .flat_map(|w| w.channels)
            .find(|c| c.id == ch)?;
        Some((held.unread, held.mentions))
    };
    assert!(
        eventually(T, || async { badge() == Some((2, 1)) }).await,
        "{:?}",
        badge()
    );
    assert_eq!(mentioned(), 1, "only the original");
}
