//! Replies from the client: answer a message, see the quote at once (before it's sent)
//! and on other devices, and see the quote follow the original's edits and deletion.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ClientMessageId, MessageId};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// The server id of `key`'s message, once sent.
async fn sent(c: &ClientHandle, key: ClientMessageId) -> MessageId {
    let id = || c.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    id().unwrap()
}

/// The newest message in `ch` as `c` holds it.
fn newest(c: &ClientHandle, ch: ChannelId) -> Option<MessageView> {
    let view = c.open_channel(ch).unwrap();
    view.rows(0..view.len()).unwrap().pop()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reply_quotes_its_original_everywhere(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let original = sent(&alice, alice.send_message(ch, "lunch?").await.unwrap()).await;
    assert!(
        eventually(T, || async {
            newest(&bob, ch).and_then(|m| m.id) == Some(original)
        })
        .await
    );

    let key = bob
        .send_reply(ch, original, "yes", Vec::new())
        .await
        .unwrap();
    let mine = bob.sent_message(key).unwrap().unwrap();
    let quote = mine.reply_to.expect("quoted at once, before it's sent");
    assert_eq!(quote.id, original);
    let held = quote.held.expect("bob holds the original");
    assert_eq!(
        (held.author.display_name.as_str(), held.body.as_str()),
        ("Alice", "lunch?")
    );

    // Alice sees it quoted too, and the quote follows her edit, then her delete.
    let quoted = |want: &'static str| {
        let alice = &alice;
        async move {
            newest(alice, ch)
                .and_then(|m| m.reply_to)
                .and_then(|q| q.held)
                .is_some_and(|h| h.body == want && !h.deleted)
        }
    };
    assert!(eventually(T, || quoted("lunch?")).await);
    alice
        .edit_message(ch, original, "lunch at 12?")
        .await
        .unwrap();
    assert!(eventually(T, || quoted("lunch at 12?")).await);
    alice.delete_message(ch, original).await.unwrap();
    assert!(
        eventually(T, || async {
            newest(&alice, ch)
                .and_then(|m| m.reply_to)
                .and_then(|q| q.held)
                .is_some_and(|h| h.deleted && h.body.is_empty())
        })
        .await
    );
    let _ = sent(&bob, key).await;
}
