//! Read state from the client (M1 slice 6): unread counts, kept in step across one
//! person's devices.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually};
use tokio::sync::broadcast;
use url::Url;
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, Seq};

const T: Duration = Duration::from_secs(5);

/// Unread count of `ch` in `c`'s sidebar; `None` until the channel is known.
fn unread(c: &ClientHandle, ch: ChannelId) -> Option<u32> {
    let channel = c
        .workspaces()
        .ok()?
        .into_iter()
        .flat_map(|w| w.channels)
        .find(|x| x.id == ch);
    match channel {
        Some(x) => Some(x.unread),
        None => c
            .directs()
            .ok()?
            .into_iter()
            .find(|d| d.id == ch)
            .map(|d| d.unread),
    }
}

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// A second device of `user`: its own cache, the same account.
async fn device(env: &Env, origin: Url, user: &str, device: &str) -> ClientHandle {
    let c = ClientHandle::login(
        env.config(origin, &format!("{user}-{device}")),
        user,
        PW,
        None,
    )
    .await
    .unwrap();
    online(&c).await;
    c
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn reading_on_one_device_clears_unread_on_the_others(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let laptop = device(&env, env.origin(), "bob", "laptop").await;
    let phone = device(&env, env.origin(), "bob", "phone").await;
    let ch = env.s.a_general;
    for text in ["one", "two", "three"] {
        alice.send_message(ch, text).await.unwrap();
    }
    assert!(
        eventually(T, || async {
            unread(&laptop, ch) == Some(3) && unread(&phone, ch) == Some(3)
        })
        .await
    );
    assert_eq!(
        unread(&alice, ch),
        Some(0),
        "your own messages aren't unread"
    );

    laptop.mark_read(ch).await.unwrap();
    assert_eq!(unread(&laptop, ch), Some(0), "at once where you read");
    assert!(
        eventually(T, || async { unread(&phone, ch) == Some(0) }).await,
        "live on your other devices"
    );
    let tablet = device(&env, env.origin(), "bob", "tablet").await;
    assert!(
        eventually(T, || async { unread(&tablet, ch) == Some(0) }).await,
        "and on a device that signs in later"
    );
}

/// Reading on from where you stopped: your other devices see how far you got, and a
/// mark further back (or repeated) changes nothing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn reading_part_of_a_channel_leaves_the_rest_unread_everywhere(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let laptop = device(&env, env.origin(), "bob", "laptop").await;
    let phone = device(&env, env.origin(), "bob", "phone").await;
    let ch = env.s.a_general;
    for text in ["one", "two", "three", "four"] {
        alice.send_message(ch, text).await.unwrap();
    }
    let both = |n| {
        let (laptop, phone) = (&laptop, &phone);
        eventually(T, move || async move {
            unread(laptop, ch) == Some(n) && unread(phone, ch) == Some(n)
        })
    };
    assert!(both(4).await);
    assert!(laptop.holds_unread(ch).unwrap());
    assert!(laptop.load_unread(ch).await.unwrap(), "all here already");

    let second = Seq::try_from(laptop.read_up_to(ch).unwrap().get() + 2).unwrap();
    laptop.mark_read_to(ch, second).await.unwrap();
    assert_eq!(unread(&laptop, ch), Some(2), "at once where you read");
    assert!(both(2).await, "and on your other devices");

    let first = Seq::try_from(second.get() - 1).unwrap();
    laptop.mark_read_to(ch, first).await.unwrap();
    phone.mark_read_to(ch, first).await.unwrap();
    assert_eq!(laptop.read_up_to(ch).unwrap(), second, "never back");
    assert_eq!(phone.read_up_to(ch).unwrap(), second);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn replying_reads_what_came_before_and_deleted_messages_dont_count(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice.send_message(ch, "question?").await.unwrap();
    alice.send_message(ch, "anyone?").await.unwrap();
    assert!(eventually(T, || async { unread(&bob, ch) == Some(2) }).await);
    bob.send_message(ch, "here").await.unwrap();
    assert!(eventually(T, || async { unread(&bob, ch) == Some(0) }).await);

    alice.send_message(ch, "great").await.unwrap();
    let key = alice.send_message(ch, "typo").await.unwrap();
    assert!(eventually(T, || async { unread(&bob, ch) == Some(2) }).await);
    // Bob may see it before alice's device has the server's answer: wait for her id.
    let id = || alice.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    let typo = id().unwrap();
    alice.delete_message(ch, typo).await.unwrap();
    assert!(eventually(T, || async { unread(&bob, ch) == Some(1) }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn reading_while_offline_reaches_other_devices_after_reconnecting(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via_proxy = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let alice = env.client("alice").await;
    online(&alice).await;
    let laptop = device(&env, via_proxy, "bob", "laptop").await;
    let phone = device(&env, env.origin(), "bob", "phone").await;
    let ch = env.s.a_general;
    alice.send_message(ch, "hi bob").await.unwrap();
    assert!(
        eventually(T, || async {
            unread(&laptop, ch) == Some(1) && unread(&phone, ch) == Some(1)
        })
        .await
    );

    proxy.set_accepting(false);
    proxy.cut_all().await;
    assert!(
        eventually(T, || async {
            matches!(laptop.connection(), ConnectionState::Offline { .. })
        })
        .await
    );
    laptop.mark_read(ch).await.unwrap();
    assert_eq!(unread(&laptop, ch), Some(0));
    proxy.set_accepting(true);
    assert!(
        eventually(Duration::from_secs(15), || async {
            unread(&phone, ch) == Some(0)
        })
        .await,
        "the read was kept and sent once back online"
    );
}

/// Unread messages in `ch` that mention `c`'s person; `None` until the channel is known.
fn mentions(c: &ClientHandle, ch: ChannelId) -> Option<u32> {
    let channel = c
        .workspaces()
        .ok()?
        .into_iter()
        .flat_map(|w| w.channels)
        .find(|x| x.id == ch)?;
    Some(channel.mentions)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn unread_mentions_of_you_are_counted_apart(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    // Your own message, sent first (posting reads what came before it).
    let before = bob.read_up_to(ch).unwrap();
    bob.send_message(ch, "note to self, @bob").await.unwrap();
    let sent = || async { bob.read_up_to(ch).unwrap() > before };
    assert!(eventually(T, sent).await, "the server took it");
    let texts = [
        "morning",
        "@bob can you look?",
        "thanks @Bob.",
        "mail bob@example.org",
    ];
    for text in texts {
        alice.send_message(ch, text).await.unwrap();
    }
    assert!(eventually(T, || async { unread(&bob, ch) == Some(4) }).await);
    assert_eq!(
        mentions(&bob, ch),
        Some(2),
        "only others', and real mentions"
    );
    assert_eq!(mentions(&alice, ch), Some(0));
    bob.mark_read(ch).await.unwrap();
    assert_eq!(mentions(&bob, ch), Some(0), "read: no longer new");
}

/// The place of the message `key` alice sent, once her device has the server's answer.
async fn sent_seq(alice: &ClientHandle, key: yapp_domain::ClientMessageId) -> yapp_domain::Seq {
    let seq = || alice.sent_message(key).unwrap().and_then(|m| m.seq);
    assert!(eventually(T, || async { seq().is_some() }).await);
    seq().unwrap()
}

/// Whether the next change of a read mark that `events` tell of was Mark unread.
async fn said_marked_unread(events: &mut broadcast::Receiver<ClientEvent>) -> bool {
    let told = tokio::time::timeout(T, async {
        loop {
            if let ClientEvent::ReadChanged { marked_unread, .. } = events.recv().await.unwrap() {
                return marked_unread;
            }
        }
    });
    told.await.expect("told of it")
}

/// Mark unread (`read.unread.v1`) from a message on: unread at once where you chose it,
/// live on your other devices, and for a device that signs in later.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn marking_unread_on_one_device_moves_the_mark_back_on_all(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let laptop = device(&env, env.origin(), "bob", "laptop").await;
    let phone = device(&env, env.origin(), "bob", "phone").await;
    let ch = env.s.a_general;
    alice.send_message(ch, "one").await.unwrap();
    let two = alice.send_message(ch, "two").await.unwrap();
    alice.send_message(ch, "three").await.unwrap();
    let from = sent_seq(&alice, two).await;
    assert!(eventually(T, || async { unread(&laptop, ch) == Some(3) }).await);
    // Listening from before the read: it's said a moment after the count is down.
    let mut on_phone = phone.events();
    laptop.mark_read(ch).await.unwrap();
    assert!(!said_marked_unread(&mut on_phone).await, "read");
    assert_eq!(unread(&phone, ch), Some(0));
    assert!(laptop.server_has_mark_unread());

    laptop.mark_unread(ch, from).await.unwrap();
    assert_eq!(unread(&laptop, ch), Some(2), "two and three, at once");
    assert!(
        eventually(T, || async { unread(&phone, ch) == Some(2) }).await,
        "live on your other devices"
    );
    assert!(
        said_marked_unread(&mut on_phone).await,
        "said to be marked unread, not read"
    );
    let tablet = device(&env, env.origin(), "bob", "tablet").await;
    assert!(
        eventually(T, || async { unread(&tablet, ch) == Some(2) }).await,
        "and on a device that signs in later"
    );
    phone.mark_read(ch).await.unwrap();
    assert!(
        eventually(T, || async { unread(&laptop, ch) == Some(0) }).await,
        "reading again reads it everywhere"
    );
}

/// A read still waiting to be sent doesn't undo a Mark unread made right after it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn marking_unread_right_after_reading_sticks(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let laptop = device(&env, env.origin(), "bob", "laptop").await;
    let ch = env.s.a_general;
    let one = alice.send_message(ch, "one").await.unwrap();
    alice.send_message(ch, "two").await.unwrap();
    let from = sent_seq(&alice, one).await;
    assert!(eventually(T, || async { unread(&laptop, ch) == Some(2) }).await);
    laptop.mark_read(ch).await.unwrap();
    laptop.mark_unread(ch, from).await.unwrap();
    assert_eq!(unread(&laptop, ch), Some(2));
    // Past the batch the read waited in: the server must still say unread.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let later = device(&env, env.origin(), "bob", "later").await;
    assert!(eventually(T, || async { unread(&later, ch) == Some(2) }).await);
    assert_eq!(unread(&laptop, ch), Some(2), "nor here");
}

/// Marked unread on one device while another still has a read waiting to be sent: that
/// read goes no further than the new mark, so it doesn't read it all again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_read_waiting_on_another_device_doesnt_undo_a_mark_unread(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let laptop = device(&env, env.origin(), "bob", "laptop").await;
    let phone = device(&env, env.origin(), "bob", "phone").await;
    let ch = env.s.a_general;
    alice.send_message(ch, "one").await.unwrap();
    let two = alice.send_message(ch, "two").await.unwrap();
    let from = sent_seq(&alice, two).await;
    assert!(eventually(T, || async { unread(&phone, ch) == Some(2) }).await);
    phone.mark_read(ch).await.unwrap();
    assert!(eventually(T, || async { unread(&laptop, ch) == Some(0) }).await);
    alice.send_message(ch, "three").await.unwrap();
    assert!(
        eventually(T, || async {
            unread(&laptop, ch) == Some(1) && unread(&phone, ch) == Some(1)
        })
        .await
    );

    // The laptop reads "three"; before its read goes out, the phone marks unread from
    // "two" on.
    laptop.mark_read(ch).await.unwrap();
    phone.mark_unread(ch, from).await.unwrap();
    assert!(eventually(T, || async { unread(&laptop, ch) == Some(2) }).await);
    // Past the batch the laptop's read waited in.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let later = device(&env, env.origin(), "bob", "later").await;
    assert!(eventually(T, || async { unread(&later, ch) == Some(2) }).await);
    assert_eq!(unread(&phone, ch), Some(2), "nor read again on the phone");
}
