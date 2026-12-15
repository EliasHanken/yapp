//! Threads in the client (ADR-0015): thread replies are cached rows with no channel seq,
//! listed by their own timeline, never in the channel's; queued per thread; and a sent
//! thread reply is never taken for an unsent message.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use time::macros::datetime;
use yapp_client_core::cache::{Cache, DeliveryState, Timeline};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{
    ChannelId, ChannelKind, ClientMessageId, MessageBody, MessageId, Role, Seq, UserId, WorkspaceId,
};
use yapp_protocol::http::{ChannelDto, MessageDto, ThreadDto, UserDto, WorkspaceDto};

const T: Duration = Duration::from_secs(5);

struct Fx {
    dir: tempfile::TempDir,
    cache: Cache,
    x: ChannelId,
    y: ChannelId,
    me: UserDto,
    bob: UserDto,
}

fn user(name: &str) -> UserDto {
    UserDto {
        id: UserId::new(),
        username: name.into(),
        display_name: name.into(),
        avatar: None,
    }
}

fn seq(n: i64) -> Seq {
    Seq::try_from(n).unwrap()
}

fn body(text: &str) -> MessageBody {
    MessageBody::parse(text).unwrap()
}

/// A channel message at `n`.
fn msg(ch: ChannelId, n: i64, author: &UserDto, text: &str) -> MessageDto {
    MessageDto {
        id: MessageId::new(),
        channel_id: ch,
        seq: Some(seq(n)),
        author: author.clone(),
        client_message_id: ClientMessageId::new(),
        body: text.into(),
        created_at: datetime!(2026-12-15 10:00:00 UTC) + time::Duration::seconds(n),
        edited_at: None,
        deleted: false,
        rev: 0,
        attachments: Vec::new(),
        reply_to: None,
        reactions: None,
        gif: None,
        call: None,
        thread_root: None,
        thread_seq: None,
        thread: None,
    }
}

/// Reply `n` in the thread under `root`, only in the thread.
fn reply(root: &MessageDto, n: i64, author: &UserDto, text: &str) -> MessageDto {
    MessageDto {
        seq: None,
        thread_root: Some(root.id),
        thread_seq: Some(seq(n)),
        created_at: root.created_at + time::Duration::minutes(n),
        ..msg(root.channel_id, 1, author, text)
    }
}

fn summary(root: &MessageDto, count: u32, repliers: &[&UserDto], rev: u64) -> ThreadDto {
    ThreadDto {
        root_id: root.id,
        channel_id: root.channel_id,
        last_seq: seq(i64::from(count)),
        reply_count: count,
        last_reply_at: root.created_at + time::Duration::minutes(i64::from(count)),
        repliers: repliers.iter().map(|u| (*u).clone()).collect(),
        rev,
    }
}

async fn fixture() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
    let ws = WorkspaceId::new();
    let (x, y) = (ChannelId::new(), ChannelId::new());
    let chan = |id, name: &str| ChannelDto {
        id,
        workspace_id: ws,
        name: name.into(),
        kind: ChannelKind::Public,
        medium: Default::default(),
        latest_seq: Seq::ZERO,
        last_read_seq: Seq::ZERO,
        topic: String::new(),
        muted: false,
    };
    cache
        .upsert_directory(
            vec![WorkspaceDto {
                id: ws,
                name: "W".into(),
                role: Role::Member,
                channels: vec![chan(x, "x"), chan(y, "y")],
            }],
            vec![],
        )
        .await
        .unwrap();
    Fx {
        dir,
        cache,
        x,
        y,
        me: user("me"),
        bob: user("bob"),
    }
}

fn bodies(cache: &Cache, timeline: Timeline) -> Vec<String> {
    let view = cache.open_timeline(timeline).unwrap();
    view.rows(0..view.len())
        .unwrap()
        .into_iter()
        .map(|r| r.body)
        .collect()
}

fn thread_of(root: &MessageDto) -> Timeline {
    Timeline::Thread {
        channel: root.channel_id,
        root: root.id,
    }
}

#[tokio::test]
async fn channel_view_leaves_thread_replies_out() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    let next = msg(f.x, 2, &f.bob, "next");
    f.cache
        .apply_messages(vec![
            root.clone(),
            reply(&root, 1, &f.bob, "sent reply"),
            next,
        ])
        .await
        .unwrap();
    f.cache
        .enqueue_send_in_thread(
            f.x,
            root.id,
            ClientMessageId::new(),
            body("pending reply"),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    f.cache
        .enqueue_send(
            f.x,
            ClientMessageId::new(),
            body("pending here"),
            f.me.clone(),
            2,
        )
        .await
        .unwrap();

    // Not counted, not keyed among the sent rows, not among the local ones.
    let mut view = f.cache.open_channel(f.x).unwrap();
    assert_eq!(view.len(), 3);
    assert_eq!(
        bodies(&f.cache, Timeline::Channel(f.x)),
        ["root", "next", "pending here"]
    );
    // A refresh after more replies arrive keeps them out too.
    f.cache
        .apply_messages(vec![reply(&root, 2, &f.me, "another")])
        .await
        .unwrap();
    view.refresh().unwrap();
    assert_eq!(view.len(), 3);
    let rows = view.rows(0..3).unwrap();
    assert!(rows.iter().all(|r| r.thread_root.is_none()));
    assert_eq!(f.cache.holes(f.x).unwrap(), Vec::new(), "no hole for them");
}

#[tokio::test]
async fn thread_view_orders_by_thread_seq_with_pending_last() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    f.cache.apply_messages(vec![root.clone()]).await.unwrap();
    f.cache
        .enqueue_send_in_thread(
            f.x,
            root.id,
            ClientMessageId::new(),
            body("mine"),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    // Arriving out of order.
    f.cache
        .apply_messages(vec![
            reply(&root, 3, &f.bob, "three"),
            reply(&root, 1, &f.bob, "one"),
            reply(&root, 2, &f.bob, "two"),
        ])
        .await
        .unwrap();
    let view = f.cache.open_timeline(thread_of(&root)).unwrap();
    let rows = view.rows(0..view.len()).unwrap();
    let shown: Vec<_> = rows.iter().map(|r| r.body.as_str()).collect();
    assert_eq!(shown, ["one", "two", "three", "mine"]);
    assert_eq!(rows[3].state, DeliveryState::Pending);
    assert_eq!(rows[0].thread_seq, Some(seq(1)));
    assert_eq!(view.position_of(rows[3].local_id).unwrap(), Some(3));
    assert_eq!(view.position_of(rows[1].local_id).unwrap(), Some(1));
    // Another thread's replies aren't in it.
    let other = msg(f.x, 2, &f.bob, "other root");
    f.cache
        .apply_messages(vec![other.clone(), reply(&other, 1, &f.bob, "elsewhere")])
        .await
        .unwrap();
    assert_eq!(bodies(&f.cache, thread_of(&root)).len(), 4);
    assert_eq!(bodies(&f.cache, thread_of(&other)), ["elsewhere"]);
}

#[tokio::test]
async fn a_sent_reply_reconciles_its_pending_row() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    f.cache.apply_messages(vec![root.clone()]).await.unwrap();
    let key = ClientMessageId::new();
    f.cache
        .enqueue_send_in_thread(f.x, root.id, key, body("mine"), f.me.clone(), 1)
        .await
        .unwrap();
    let sent = MessageDto {
        client_message_id: key,
        ..reply(&root, 1, &f.me, "mine")
    };
    let delta = f.cache.apply_messages(vec![sent.clone()]).await.unwrap();
    assert_eq!(delta.threads, [(f.x, root.id)]);
    let view = f.cache.open_timeline(thread_of(&root)).unwrap();
    let rows = view.rows(0..view.len()).unwrap();
    assert_eq!(rows.len(), 1, "one row, not a pending copy beside it");
    assert_eq!(
        (rows[0].id, &rows[0].state),
        (Some(sent.id), &DeliveryState::Sent)
    );
    assert!(f.cache.next_outbox(i64::MAX).unwrap().is_empty());
}

#[tokio::test]
async fn a_stuck_thread_reply_does_not_hold_up_the_channel() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    f.cache.apply_messages(vec![root.clone()]).await.unwrap();
    let t1 = f
        .cache
        .enqueue_send_in_thread(
            f.x,
            root.id,
            ClientMessageId::new(),
            body("t1"),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    let _t2 = f
        .cache
        .enqueue_send_in_thread(
            f.x,
            root.id,
            ClientMessageId::new(),
            body("t2"),
            f.me.clone(),
            2,
        )
        .await
        .unwrap();
    let x1 = f
        .cache
        .enqueue_send(f.x, ClientMessageId::new(), body("x1"), f.me.clone(), 3)
        .await
        .unwrap();
    let heads = |now| {
        let mut h: Vec<(i64, Option<MessageId>)> = f
            .cache
            .next_outbox(now)
            .unwrap()
            .iter()
            .map(|o| (o.local_id, o.thread_root))
            .collect();
        h.sort_unstable();
        h
    };
    // One head per timeline: the thread's first reply, and the channel's message.
    assert_eq!(heads(100), [(t1, Some(root.id)), (x1, None)]);
    // The thread's head waiting for a retry holds up its thread only.
    f.cache
        .schedule_retry(t1, 1_000, "timeout".into())
        .await
        .unwrap();
    assert_eq!(heads(100), [(x1, None)]);
    assert_eq!(f.cache.next_outbox_due().unwrap(), Some(3));
}

#[tokio::test]
async fn purge_removes_sent_thread_replies() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    f.cache
        .apply_messages(vec![root.clone(), reply(&root, 1, &f.bob, "sent reply")])
        .await
        .unwrap();
    f.cache
        .apply_thread(summary(&root, 1, &[&f.bob], 1))
        .await
        .unwrap();
    f.cache
        .enqueue_send_in_thread(
            f.x,
            root.id,
            ClientMessageId::new(),
            body("unsent"),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    f.cache.purge_channel_history(f.x).await.unwrap();
    assert_eq!(
        bodies(&f.cache, thread_of(&root)),
        ["unsent"],
        "only what's unsent stays"
    );
    assert!(bodies(&f.cache, Timeline::Channel(f.x)).is_empty());
    assert_eq!(f.cache.next_outbox(i64::MAX).unwrap().len(), 1);
}

#[tokio::test]
async fn a_root_shows_its_newest_summary() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    let root = MessageDto {
        thread: Some(summary(&root, 2, &[&f.bob, &f.me], 5)),
        ..root
    };
    f.cache.apply_messages(vec![root.clone()]).await.unwrap();
    let shown = |f: &Fx| {
        let view = f.cache.open_channel(f.x).unwrap();
        view.rows(0..1).unwrap()[0]
            .thread
            .clone()
            .expect("a summary")
    };
    let held = shown(&f);
    assert_eq!(held.reply_count, 2);
    let names: Vec<_> = held.repliers.iter().map(|u| u.username.as_str()).collect();
    assert_eq!(names, ["bob", "me"]);

    assert!(
        f.cache
            .apply_thread(summary(&root, 3, &[&f.me], 6))
            .await
            .unwrap()
    );
    assert_eq!(shown(&f).reply_count, 3);
    // An older one arriving late changes nothing.
    assert!(
        !f.cache
            .apply_thread(summary(&root, 1, &[&f.bob], 4))
            .await
            .unwrap()
    );
    assert_eq!(shown(&f).reply_count, 3);
    // Neither does the root arriving again with its older copy.
    f.cache.apply_messages(vec![root]).await.unwrap();
    assert_eq!(shown(&f).reply_count, 3);
    // A summary for a channel this cache doesn't hold is dropped.
    let elsewhere = msg(ChannelId::new(), 1, &f.bob, "x");
    assert!(
        !f.cache
            .apply_thread(summary(&elsewhere, 1, &[], 1))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn local_reads_leave_thread_replies_out() {
    let f = fixture().await;
    let root = msg(f.y, 1, &f.bob, "root");
    f.cache
        .apply_messages(vec![root.clone(), reply(&root, 1, &f.bob, "hey @me zebra")])
        .await
        .unwrap();
    let ws = &f.cache.workspaces(f.me.id, "me").unwrap()[0];
    let y = ws.channels.iter().find(|c| c.id == f.y).unwrap();
    assert_eq!((y.unread, y.mentions), (1, 0), "the root only");
    // Mentions and search in threads come with their own slices (6, 7).
    assert!(
        f.cache
            .mentions(f.me.id, "me", 10, |_| false)
            .unwrap()
            .is_empty()
    );
    assert!(f.cache.search("zebra", 10).unwrap().is_empty());
}

/// Whether the cache at `path` indexes thread seqs only for replies: a channel message
/// (nearly every row) has none to index.
fn thread_index_is_partial(path: &std::path::Path) -> bool {
    let c = rusqlite::Connection::open(path).unwrap();
    c.query_row(
        "SELECT partial FROM pragma_index_list('messages') WHERE name = 'messages_thread'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[tokio::test]
async fn migration_17_to_18_keeps_unsent_messages() {
    let f = fixture().await;
    let path = f.dir.path().join("c.sqlite3");
    assert!(thread_index_is_partial(&path), "a new cache");
    f.cache
        .enqueue_send(f.x, ClientMessageId::new(), body("unsent"), f.me.clone(), 1)
        .await
        .unwrap();
    let Fx {
        dir: _dir,
        cache,
        x,
        me,
        ..
    } = f;
    cache.close().await;
    drop(cache);
    {
        // Back to the v17 shape.
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "DROP TABLE threads;
             DROP INDEX messages_thread;
             DROP INDEX messages_local;
             CREATE INDEX messages_local ON messages (channel_id, local_id) WHERE seq IS NULL;
             ALTER TABLE messages DROP COLUMN thread_root;
             ALTER TABLE messages DROP COLUMN thread_seq;
             ALTER TABLE outbox DROP COLUMN thread_root;
             PRAGMA user_version = 17;",
        )
        .unwrap();
    }
    let cache = Cache::open(&path).unwrap();
    assert!(thread_index_is_partial(&path), "a migrated cache");
    assert_eq!(
        cache.next_outbox(i64::MAX).unwrap().len(),
        1,
        "still queued"
    );
    assert_eq!(bodies(&cache, Timeline::Channel(x)), ["unsent"]);
    // And it holds threads now.
    let root = msg(x, 1, &me, "root");
    cache
        .apply_messages(vec![root.clone(), reply(&root, 1, &me, "in it")])
        .await
        .unwrap();
    assert_eq!(bodies(&cache, thread_of(&root)), ["in it"]);
}

// ---- with a server ---------------------------------------------------------------------

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// The server id of `key`'s message, once sent.
async fn sent(c: &ClientHandle, key: ClientMessageId) -> MessageId {
    let id = || c.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(
        eventually(T, || async { id().is_some() }).await,
        "sent in time"
    );
    id().unwrap()
}

fn thread_bodies(c: &ClientHandle, ch: ChannelId, root: MessageId) -> Vec<String> {
    let view = c.open_thread(ch, root).unwrap();
    view.rows(0..view.len())
        .unwrap()
        .into_iter()
        .map(|r| r.body)
        .collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_apps_see_each_others_replies_live(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    assert!(alice.server_has_threads());
    let ch = env.s.a_general;
    let root = sent(&alice, alice.send_message(ch, "lunch?").await.unwrap()).await;
    assert!(eventually(T, || async { bob.message(root).unwrap().is_some() }).await);

    let mut events = bob.events();
    let key = alice.send_in_thread(ch, root, "noon?", None).await.unwrap();
    let first = sent(&alice, key).await;
    assert!(
        eventually(T, || async { thread_bodies(&bob, ch, root) == ["noon?"] }).await,
        "bob sees the reply live"
    );
    let summary = || bob.message(root).unwrap().and_then(|m| m.thread);
    assert!(
        eventually(T, || async {
            summary().is_some_and(|t| t.reply_count == 1)
        })
        .await
    );
    assert_eq!(summary().unwrap().repliers[0].username, "alice");
    let mut told = false;
    while let Ok(ev) = events.try_recv() {
        told |= ev
            == ClientEvent::ThreadChanged {
                channel_id: ch,
                root,
            };
    }
    assert!(told, "bob's app was told the thread changed");

    // Bob answers, quoting alice's reply; it stays out of the channel for both.
    let key = bob
        .send_in_thread(ch, root, "yes", Some(first))
        .await
        .unwrap();
    sent(&bob, key).await;
    assert!(
        eventually(T, || async {
            thread_bodies(&alice, ch, root) == ["noon?", "yes"]
        })
        .await
    );
    let quoted = bob.sent_message(key).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(quoted.id, first);
    for c in [&alice, &bob] {
        let view = c.open_channel(ch).unwrap();
        assert_eq!(view.len(), 1, "only the root in the channel");
    }
    assert_eq!(alice.unread(ch).unwrap(), 0);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn opening_a_thread_fetches_its_replies(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let root = sent(&alice, alice.send_message(ch, "root").await.unwrap()).await;
    for i in 0..3 {
        sent(
            &alice,
            alice
                .send_in_thread(ch, root, &format!("r{i}"), None)
                .await
                .unwrap(),
        )
        .await;
    }
    // A device that wasn't connected when they were sent.
    let bob = env.client("bob").await;
    online(&bob).await;
    assert!(eventually(T, || async { bob.message(root).unwrap().is_some() }).await);
    assert!(thread_bodies(&bob, ch, root).is_empty());
    bob.refresh_thread(ch, root).await.unwrap();
    assert_eq!(thread_bodies(&bob, ch, root), ["r0", "r1", "r2"]);
    assert_eq!(
        bob.load_older_in_thread(ch, root).await.unwrap(),
        0,
        "all here"
    );
    let held = bob.message(root).unwrap().unwrap().thread.unwrap();
    assert_eq!(held.reply_count, 3);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_thread_reply_queues_while_offline(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let root = sent(&alice, alice.send_message(ch, "root").await.unwrap()).await;
    env.stop_server().await;
    let key = alice.send_in_thread(ch, root, "later", None).await.unwrap();
    let pending = alice.sent_message(key).unwrap().unwrap();
    assert_eq!(pending.state, DeliveryState::Pending);
    assert_eq!(thread_bodies(&alice, ch, root), ["later"]);
    env.start_server().await;
    support::back_online(&[&alice]).await;
    sent(&alice, key).await;
    let row = alice.sent_message(key).unwrap().unwrap();
    assert_eq!((row.seq, row.thread_seq), (None, Some(seq(1))));
}
