//! Editing and deleting messages from the client (M1 slice 5).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually};
use url::Url;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::ChannelId;

const T: Duration = Duration::from_secs(5);

/// (body, edited) of every visible row; empty until the channel is known.
/// The server ids of `c`'s rows in `ch`, once every row has one (sent and answered).
fn sent_ids(c: &ClientHandle, ch: ChannelId) -> Option<Vec<yapp_domain::MessageId>> {
    let v = c.open_channel(ch).ok()?;
    v.rows(0..v.len()).ok()?.into_iter().map(|r| r.id).collect()
}

fn shown(c: &ClientHandle, ch: ChannelId) -> Vec<(String, bool)> {
    let Ok(v) = c.open_channel(ch) else {
        return Vec::new();
    };
    v.rows(0..v.len())
        .unwrap()
        .into_iter()
        .map(|r| (r.body, r.edited))
        .collect()
}

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn edits_and_deletes_show_here_at_once_and_live_elsewhere(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&bob).await;
    online(&alice).await;
    let ch = env.s.a_general;
    alice.send_message(ch, "helo").await.unwrap();
    alice.send_message(ch, "oops").await.unwrap();
    assert!(
        eventually(T, || async {
            shown(&alice, ch).len() == 2 && shown(&bob, ch).len() == 2
        })
        .await
    );
    // Bob may see them before alice's device has the server's answers.
    assert!(eventually(T, || async { sent_ids(&alice, ch).is_some() }).await);
    let ids = sent_ids(&alice, ch).unwrap();

    alice.edit_message(ch, ids[0], "hello").await.unwrap();
    alice.delete_message(ch, ids[1]).await.unwrap();
    assert_eq!(
        shown(&alice, ch),
        [("hello".to_string(), true)],
        "no waiting for the echo"
    );
    assert!(
        eventually(T, || async {
            shown(&bob, ch) == [("hello".to_string(), true)]
        })
        .await,
        "bob sees the edit and the message gone: {:?}",
        shown(&bob, ch)
    );
    assert!(
        bob.search("oops", 10).unwrap().is_empty(),
        "deleted text isn't searchable"
    );

    assert!(matches!(
        bob.edit_message(ch, ids[0], "mine").await,
        Err(ClientError::Forbidden)
    ));
    assert!(matches!(
        alice.edit_message(ch, ids[0], "  ").await,
        Err(ClientError::InvalidMessage(_))
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_client_that_was_offline_catches_up_on_edits_and_deletes(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let bob = ClientHandle::login(env.config(origin, "bob"), "bob", PW, None)
        .await
        .unwrap();
    let alice = env.client("alice").await;
    online(&bob).await;
    online(&alice).await;
    let ch = env.s.a_general;
    alice.send_message(ch, "first").await.unwrap();
    alice.send_message(ch, "second").await.unwrap();
    assert!(eventually(T, || async { shown(&bob, ch).len() == 2 }).await);
    // Bob may see them before alice's device has the server's answers.
    assert!(eventually(T, || async { sent_ids(&alice, ch).is_some() }).await);
    let ids = sent_ids(&alice, ch).unwrap();

    proxy.set_accepting(false);
    proxy.cut_all().await;
    assert!(
        eventually(T, || async {
            matches!(bob.connection(), ConnectionState::Offline { .. })
        })
        .await
    );
    alice
        .edit_message(ch, ids[0], "first, edited")
        .await
        .unwrap();
    alice.delete_message(ch, ids[1]).await.unwrap();
    proxy.set_accepting(true);

    assert!(
        eventually(Duration::from_secs(15), || async {
            shown(&bob, ch) == [("first, edited".to_string(), true)]
        })
        .await,
        "after reconnecting bob has {:?}",
        shown(&bob, ch)
    );
}
