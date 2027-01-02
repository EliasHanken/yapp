//! Threads in the client (ADR-0015): thread replies are cached rows with no channel seq,
//! listed by their own timeline, never in the channel's; queued per thread; and a sent
//! thread reply is never taken for an unsent message.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, eventually};
use time::macros::datetime;
use yapp_client_core::cache::{Cache, DeliveryState, MentionScope, Timeline};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{
    ChannelId, ChannelKind, ClientMessageId, MessageBody, MessageId, Role, Seq, UserId, WorkspaceId,
};
use yapp_protocol::http::{
    ChannelDto, FollowedThreadDto, MessageDto, ThreadDto, ThreadStateDto, UserDto, WorkspaceDto,
};

const T: Duration = support::PATIENCE;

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
        bot: false,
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
        forum_post: None,
        forwarded: None,
        components: Vec::new(),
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
        poll: None,
        event: None,
        play: None,
        ask: None,
        silent: false,
        link_cards: None,
    }
}

/// Reply `n` in the thread under `root`, only in the thread.
fn reply(root: &MessageDto, n: i64, author: &UserDto, text: &str) -> MessageDto {
    MessageDto {
        components: Vec::new(),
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
        muted_until: None,
        slow_mode_s: 0,
        room: None,
        access: Default::default(),
        repository: None,
    };
    cache
        .upsert_directory(
            vec![WorkspaceDto {
                id: ws,
                name: "W".into(),
                role: Role::Member,
                sign_up_allowed: false,
                channels: vec![chan(x, "x"), chan(y, "y")],
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
                welcome_waits: false,
                everyone_moves: false,
                may_start_rooms: false,
                may_make_events: false,
                everyone_starts_rooms: false,
                everyone_makes_events: false,
                link_cards_off: false,
                games_off: false,
                kept_out: Vec::new(),
                tone: Default::default(),
                soundboard: false,
                standing: None,
                sections: Vec::new(),
                look: Default::default(),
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
        components: Vec::new(),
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
        components: Vec::new(),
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
async fn channel_counts_and_search_leave_thread_replies_out() {
    let f = fixture().await;
    let root = msg(f.y, 1, &f.bob, "root");
    f.cache
        .apply_messages(vec![root.clone(), reply(&root, 1, &f.bob, "hey @me zebra")])
        .await
        .unwrap();
    let ws = &f.cache.workspaces(f.me.id, "me", |_| false).unwrap()[0];
    let y = ws.channels.iter().find(|c| c.id == f.y).unwrap();
    assert_eq!(
        (y.unread, y.mentions),
        (1, 0),
        "the root only: a thread's mention is in Your mentions, not the channel's badge"
    );
}

/// Slice 7: search finds replies only in a thread too, saying which thread, so the app
/// opens it there; a reply also sent to the channel is found once, in the channel.
#[tokio::test]
async fn local_search_finds_thread_replies_with_their_thread() {
    let f = fixture().await;
    let root = msg(f.y, 1, &f.bob, "root");
    let only = reply(&root, 1, &f.bob, "zebra in the thread");
    let also = MessageDto {
        seq: Some(seq(2)),
        ..reply(&root, 2, &f.bob, "zebra also in the channel")
    };
    f.cache
        .apply_messages(vec![root.clone(), only.clone(), also.clone()])
        .await
        .unwrap();
    // #237 review: your reply not sent yet has no id, but is found with its thread.
    let pending = f
        .cache
        .enqueue_send_in_thread(
            f.y,
            root.id,
            ClientMessageId::new(),
            body("zebra on its way"),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    let mut hits = f.cache.search("zebra", 10).unwrap();
    hits.sort_by_key(|h| h.local_id);
    let found: Vec<_> = hits.iter().map(|h| (h.channel_id, h.in_thread)).collect();
    assert_eq!(
        found,
        [(f.y, Some(root.id)), (f.y, None), (f.y, Some(root.id))]
    );
    assert_eq!(hits[2].local_id, pending, "opened in its thread at its row");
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
            "DROP TABLE forum_posts;
             ALTER TABLE messages DROP COLUMN post_title;
             DROP TABLE reminder_notices;
             DROP TABLE thread_follows;
             DROP TABLE thread_drafts;
             DROP TABLE threads;
             DROP INDEX messages_thread_author;
             DROP INDEX messages_thread;
             DROP INDEX messages_local;
             CREATE INDEX messages_local ON messages (channel_id, local_id) WHERE seq IS NULL;
             ALTER TABLE messages DROP COLUMN thread_root;
             ALTER TABLE messages DROP COLUMN thread_seq;
             ALTER TABLE outbox DROP COLUMN thread_root;
             ALTER TABLE outbox DROP COLUMN held_until_ms;
             ALTER TABLE messages DROP COLUMN forwarded;
             ALTER TABLE messages DROP COLUMN components;
             ALTER TABLE messages DROP COLUMN poll;
             ALTER TABLE messages DROP COLUMN poll_rev;
             ALTER TABLE messages DROP COLUMN silent;
             ALTER TABLE messages DROP COLUMN also_in_channel;
             ALTER TABLE users DROP COLUMN bot;
             ALTER TABLE channels DROP COLUMN muted_until;
             DROP TABLE friends;
             DROP TABLE voice_played;
             DROP TABLE inbox_items; DROP TABLE inbox_changes;
             ALTER TABLE messages DROP COLUMN thread_read_seq;
             ALTER TABLE messages DROP COLUMN link_cards;
             ALTER TABLE messages DROP COLUMN link_cards_rev;
             ALTER TABLE messages DROP COLUMN event;
             ALTER TABLE messages DROP COLUMN event_rev;
             ALTER TABLE workspaces DROP COLUMN standing;
             DROP TABLE section_channels;
             DROP TABLE channel_sections;
             DROP TABLE channel_opened; DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
         ALTER TABLE messages DROP COLUMN agent_choice;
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

// ---- catching up (plan slice 3) ---------------------------------------------------------

/// `root` with its thread's summary at `count` replies (as history pages carry it).
fn with_summary(root: &MessageDto, count: u32, rev: u64) -> MessageDto {
    MessageDto {
        components: Vec::new(),
        thread: Some(summary(root, count, &[], rev)),
        ..root.clone()
    }
}

#[tokio::test]
async fn threads_behind_are_those_you_are_in_most_recently_active_first() {
    let f = fixture().await;
    let mine = msg(f.x, 1, &f.me, "mine");
    let replied = msg(f.y, 1, &f.bob, "replied to");
    let others = msg(f.x, 2, &f.bob, "others'");
    let current = msg(f.x, 3, &f.me, "current");
    f.cache
        .apply_messages(vec![
            // Your root, two replies behind: the earlier activity, the older revision.
            with_summary(&mine, 2, 1),
            // Your reply is held; four more aren't.
            with_summary(&replied, 5, 9),
            reply(&replied, 1, &f.me, "me too"),
            // Nobody asked for this one: it waits to be opened.
            with_summary(&others, 9, 1),
            // Caught up.
            with_summary(&current, 1, 1),
            reply(&current, 1, &f.bob, "done"),
        ])
        .await
        .unwrap();
    assert_eq!(
        f.cache.threads_behind(f.me.id).unwrap(),
        [(f.y, replied.id), (f.x, mine.id)],
        "across channels, the thread active last first"
    );
}

#[tokio::test]
async fn a_summary_ahead_of_the_cache_makes_a_hole() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.me, "root");
    f.cache
        .apply_messages(vec![
            with_summary(&root, 2, 1),
            reply(&root, 1, &f.bob, "one"),
            reply(&root, 2, &f.bob, "two"),
        ])
        .await
        .unwrap();
    assert_eq!(f.cache.thread_hole(root.id).unwrap(), None, "all held");
    // Two more replies came while this device was away; the summary says so.
    f.cache
        .apply_thread(summary(&root, 4, &[&f.bob], 2))
        .await
        .unwrap();
    assert_eq!(f.cache.thread_hole(root.id).unwrap(), Some(seq(3)..=seq(4)));
    // One arrives: the hole is what's left, never past a missing reply.
    f.cache
        .apply_messages(vec![reply(&root, 4, &f.bob, "four")])
        .await
        .unwrap();
    assert_eq!(f.cache.thread_hole(root.id).unwrap(), Some(seq(3)..=seq(4)));
    f.cache
        .apply_messages(vec![reply(&root, 3, &f.bob, "three")])
        .await
        .unwrap();
    assert_eq!(f.cache.thread_hole(root.id).unwrap(), None);
    // A thread without a summary held has nothing to measure against.
    let other = msg(f.x, 2, &f.me, "other");
    f.cache.apply_messages(vec![other.clone()]).await.unwrap();
    assert_eq!(f.cache.thread_hole(other.id).unwrap(), None);
}

#[tokio::test]
async fn a_long_way_behind_takes_the_newest_page_and_loads_older_from_there() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.me, "root");
    let mut held = vec![with_summary(&root, 3, 1)];
    held.extend((1..=3).map(|n| reply(&root, n, &f.bob, &format!("r{n}"))));
    f.cache.apply_messages(held).await.unwrap();
    // 250 replies later, only the newest page is fetched.
    let mut page = vec![with_summary(&root, 250, 2)];
    page.extend((151..=250).map(|n| reply(&root, n, &f.bob, &format!("r{n}"))));
    f.cache
        .adopt_latest_page(thread_of(&root), page)
        .await
        .unwrap();
    assert_eq!(f.cache.thread_hole(root.id).unwrap(), None, "caught up");
    assert_eq!(
        f.cache.thread_older_cursor(root.id).unwrap(),
        Some(seq(151)),
        "older replies load down from the newest run, not from the oldest held"
    );
    let mut older = vec![with_summary(&root, 250, 2)];
    older.extend((4..=150).map(|n| reply(&root, n, &f.bob, &format!("r{n}"))));
    f.cache.apply_messages(older).await.unwrap();
    assert_eq!(
        f.cache.thread_older_cursor(root.id).unwrap(),
        None,
        "all held"
    );
    // The channel's own cursors are the channel's: a thread page leaves them alone.
    assert_eq!(f.cache.holes(f.x).unwrap(), []);
    assert_eq!(f.cache.older_cursor(f.x).unwrap(), None);
}

#[tokio::test]
async fn thread_drafts_survive_a_restart() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.me, "root");
    let other = msg(f.x, 2, &f.me, "other");
    f.cache
        .apply_messages(vec![root.clone(), other.clone()])
        .await
        .unwrap();
    f.cache
        .save_draft(thread_of(&root), "half a reply")
        .await
        .unwrap();
    f.cache
        .save_draft(Timeline::Channel(f.x), "in the channel")
        .await
        .unwrap();
    let Fx { dir, cache, x, .. } = f;
    cache.close().await;
    let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
    assert_eq!(cache.draft(thread_of(&root)).unwrap(), "half a reply");
    assert_eq!(cache.draft(thread_of(&other)).unwrap(), "", "per thread");
    assert_eq!(cache.draft(Timeline::Channel(x)).unwrap(), "in the channel");
    cache.save_draft(thread_of(&root), "").await.unwrap();
    assert_eq!(cache.draft(thread_of(&root)).unwrap(), "", "cleared");
}

#[tokio::test]
async fn losing_the_channel_purges_its_threads_and_their_queue() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.me, "root");
    let kept = msg(f.y, 1, &f.me, "kept");
    f.cache
        .apply_messages(vec![
            with_summary(&root, 1, 1),
            reply(&root, 1, &f.bob, "sent"),
            with_summary(&kept, 1, 1),
            reply(&kept, 1, &f.bob, "kept reply"),
        ])
        .await
        .unwrap();
    for (r, text) in [(&root, "queued"), (&kept, "queued in y")] {
        f.cache
            .enqueue_send_in_thread(
                r.channel_id,
                r.id,
                ClientMessageId::new(),
                body(text),
                f.me.clone(),
                0,
            )
            .await
            .unwrap();
        f.cache.save_draft(thread_of(r), "draft").await.unwrap();
    }
    f.cache
        .apply_thread(summary(&root, 3, &[&f.bob], 2))
        .await
        .unwrap();

    f.cache.remove_channel(f.x).await.unwrap();
    assert!(
        bodies(&f.cache, thread_of(&root)).is_empty(),
        "its replies, sent or not"
    );
    assert_eq!(f.cache.thread_hole(root.id).unwrap(), None, "its summary");
    assert_eq!(f.cache.draft(thread_of(&root)).unwrap(), "", "its drafts");
    let queued: Vec<_> = f.cache.next_outbox(i64::MAX).unwrap();
    assert_eq!(queued.len(), 1, "only the other channel's queue");
    assert_eq!(queued[0].thread_root, Some(kept.id));
    assert_eq!(
        bodies(&f.cache, thread_of(&kept)),
        ["kept reply", "queued in y"]
    );
    assert_eq!(f.cache.draft(thread_of(&kept)).unwrap(), "draft");
}

#[tokio::test]
async fn thread_frames_after_a_reset_dedupe() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.me, "root");
    let replies = [
        reply(&root, 1, &f.bob, "one"),
        reply(&root, 2, &f.bob, "two"),
    ];
    let mut first = vec![with_summary(&root, 2, 1)];
    first.extend(replies.iter().cloned());
    f.cache.apply_messages(first).await.unwrap();
    // The server's history went back (a restore): the channel is purged and refetched,
    // and its thread frames arrive again, some twice.
    f.cache.purge_channel_history(f.x).await.unwrap();
    f.cache
        .adopt_latest_page(Timeline::Channel(f.x), vec![with_summary(&root, 2, 1)])
        .await
        .unwrap();
    for _ in 0..2 {
        f.cache.apply_messages(replies.to_vec()).await.unwrap();
        f.cache
            .apply_thread(summary(&root, 2, &[&f.bob], 1))
            .await
            .unwrap();
    }
    assert_eq!(bodies(&f.cache, thread_of(&root)), ["one", "two"]);
    assert_eq!(f.cache.thread_hole(root.id).unwrap(), None);
    assert_eq!(f.cache.open_channel(f.x).unwrap().len(), 1);
}

#[tokio::test]
async fn migration_18_to_19_keeps_queued_replies_and_summaries() {
    let f = fixture().await;
    let path = f.dir.path().join("c.sqlite3");
    let root = msg(f.x, 1, &f.me, "root");
    f.cache
        .apply_messages(vec![
            with_summary(&root, 1, 1),
            reply(&root, 1, &f.bob, "one"),
        ])
        .await
        .unwrap();
    f.cache
        .enqueue_send_in_thread(
            f.x,
            root.id,
            ClientMessageId::new(),
            body("queued"),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    let Fx {
        dir: _dir, cache, ..
    } = f;
    cache.close().await;
    drop(cache);
    {
        // Back to the v18 shape: no thread cursors, no thread drafts.
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "DROP TABLE forum_posts;
             ALTER TABLE messages DROP COLUMN post_title;
             DROP TABLE reminder_notices;
             DROP TABLE thread_follows;
             DROP TABLE thread_drafts;
             DROP INDEX threads_behind;
             DROP INDEX messages_thread_author;
             ALTER TABLE threads DROP COLUMN contiguous_seq;
             ALTER TABLE outbox DROP COLUMN held_until_ms;
             ALTER TABLE messages DROP COLUMN forwarded;
             ALTER TABLE messages DROP COLUMN components;
             ALTER TABLE messages DROP COLUMN poll;
             ALTER TABLE messages DROP COLUMN poll_rev;
             ALTER TABLE messages DROP COLUMN silent;
             ALTER TABLE messages DROP COLUMN also_in_channel;
             ALTER TABLE users DROP COLUMN bot;
             ALTER TABLE channels DROP COLUMN muted_until;
             DROP TABLE friends;
             DROP TABLE voice_played;
             DROP TABLE inbox_items; DROP TABLE inbox_changes;
             ALTER TABLE messages DROP COLUMN thread_read_seq;
             ALTER TABLE messages DROP COLUMN link_cards;
             ALTER TABLE messages DROP COLUMN link_cards_rev;
             ALTER TABLE messages DROP COLUMN event;
             ALTER TABLE messages DROP COLUMN event_rev;
             ALTER TABLE workspaces DROP COLUMN standing;
             DROP TABLE section_channels;
             DROP TABLE channel_sections;
             DROP TABLE channel_opened; DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
         ALTER TABLE messages DROP COLUMN agent_choice;
             PRAGMA user_version = 18;",
        )
        .unwrap();
    }
    let cache = Cache::open(&path).unwrap();
    assert_eq!(
        cache.next_outbox(i64::MAX).unwrap().len(),
        1,
        "still queued"
    );
    assert_eq!(bodies(&cache, thread_of(&root)), ["one", "queued"]);
    assert_eq!(
        cache
            .message(root.id)
            .unwrap()
            .unwrap()
            .thread
            .unwrap()
            .reply_count,
        1,
        "the summary kept"
    );
    assert_eq!(
        cache.thread_hole(root.id).unwrap(),
        None,
        "thread cursors start from the replies held"
    );
    cache.save_draft(thread_of(&root), "kept").await.unwrap();
    assert_eq!(cache.draft(thread_of(&root)).unwrap(), "kept");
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
    // Review of #213: "Also send to #channel" is offered only by a server that says it
    // takes the field.
    assert!(alice.server_takes_also_in_channel());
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
    support::gone_offline(&[&alice]).await;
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

// ---- reconnect and offline (plan slice 3) ------------------------------------------------

/// Long enough for the hole filler (a tick, plus a hole's minimum age, plus a fetch).
const CATCH_UP: Duration = Duration::from_secs(15);

/// `user`'s app on its own device, through `via`.
async fn device(env: &Env, via: &FaultProxy, user: &str) -> ClientHandle {
    let origin = url::Url::parse(&format!("http://{}", via.addr())).unwrap();
    let c = ClientHandle::login(env.config(origin, user), user, support::PW, None)
        .await
        .unwrap();
    online(&c).await;
    c
}

async fn reconnect(proxy: &FaultProxy, c: &ClientHandle) {
    proxy.set_accepting(true);
    support::back_online(&[c]).await;
}

async fn say(c: &ClientHandle, ch: ChannelId, text: &str) -> MessageId {
    sent(c, c.send_message(ch, text).await.unwrap()).await
}

async fn reply_in(c: &ClientHandle, ch: ChannelId, root: MessageId, text: &str) -> MessageId {
    sent(c, c.send_in_thread(ch, root, text, None).await.unwrap()).await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_summary_ahead_of_the_cache_makes_a_hole_that_opening_fills(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let bob = device(&env, &proxy, "bob").await;
    let ch = env.s.a_general;
    let root = say(&alice, ch, "root").await;
    reply_in(&alice, ch, root, "seen").await;
    assert!(eventually(T, || async { thread_bodies(&bob, ch, root) == ["seen"] }).await);

    support::cut_off(&proxy, &bob).await;
    reply_in(&alice, ch, root, "missed 1").await;
    reply_in(&alice, ch, root, "missed 2").await;
    reconnect(&proxy, &bob).await;

    // The summary catches up on reconnect, so the root's line is right at once...
    let count = || {
        bob.message(root)
            .unwrap()
            .and_then(|m| m.thread)
            .map(|t| t.reply_count)
    };
    assert!(
        eventually(T, || async { count() == Some(3) }).await,
        "{:?}",
        count()
    );
    // ...and the replies it counts are a hole, left for opening: bob isn't in this thread.
    assert_eq!(bob.thread_hole(root).unwrap(), Some(seq(2)..=seq(3)));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        thread_bodies(&bob, ch, root),
        ["seen"],
        "not fetched unasked"
    );
    assert_eq!(bob.refresh_thread(ch, root).await.unwrap(), 2);
    assert_eq!(
        thread_bodies(&bob, ch, root),
        ["seen", "missed 1", "missed 2"]
    );
    assert_eq!(bob.thread_hole(root).unwrap(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_open_thread_and_threads_you_are_in_backfill_on_reconnect(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let bob = device(&env, &proxy, "bob").await;
    let ch = env.s.a_general;
    let (mine, open, other) = (
        say(&bob, ch, "bob's").await,
        say(&alice, ch, "open").await,
        say(&alice, ch, "other").await,
    );
    let replied = say(&alice, ch, "replied in").await;
    reply_in(&bob, ch, replied, "bob was here").await;
    bob.show_thread(Some((ch, open)));

    support::cut_off(&proxy, &bob).await;
    for root in [mine, open, other, replied] {
        reply_in(&alice, ch, root, "while bob was away").await;
    }
    reconnect(&proxy, &bob).await;

    for (root, what) in [(mine, "started"), (open, "open"), (replied, "replied in")] {
        assert!(
            eventually(CATCH_UP, || async {
                thread_bodies(&bob, ch, root).contains(&"while bob was away".to_owned())
            })
            .await,
            "the thread bob {what} caught up"
        );
    }
    assert_eq!(bob.thread_hole(other).unwrap(), Some(seq(1)..=seq(1)));
    assert!(
        thread_bodies(&bob, ch, other).is_empty(),
        "others wait to be opened"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn replies_queued_offline_send_in_order_per_thread(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let alice = device(&env, &proxy, "alice").await;
    let ch = env.s.a_general;
    let (a, b) = (say(&bob, ch, "a").await, say(&bob, ch, "b").await);
    assert!(eventually(T, || async { alice.message(b).unwrap().is_some() }).await);

    support::cut_off(&proxy, &alice).await;
    let mut keys = Vec::new();
    for (root, text) in [(a, "a1"), (b, "b1"), (a, "a2"), (b, "b2"), (a, "a3")] {
        keys.push(alice.send_in_thread(ch, root, text, None).await.unwrap());
    }
    let between = alice.send_message(ch, "in the channel").await.unwrap();
    reconnect(&proxy, &alice).await;
    for key in keys.iter().chain([&between]) {
        sent(&alice, *key).await;
    }
    for c in [&alice, &bob] {
        c.refresh_thread(ch, a).await.unwrap();
        c.refresh_thread(ch, b).await.unwrap();
        assert_eq!(thread_bodies(c, ch, a), ["a1", "a2", "a3"]);
        assert_eq!(thread_bodies(c, ch, b), ["b1", "b2"]);
    }
    let seqs: Vec<_> = keys[..2]
        .iter()
        .map(|k| alice.sent_message(*k).unwrap().unwrap().thread_seq)
        .collect();
    assert_eq!(seqs, [Some(seq(1)), Some(seq(1))]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reply_to_a_root_deleted_meanwhile_still_sends(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let alice = device(&env, &proxy, "alice").await;
    let ch = env.s.a_general;
    let root = say(&bob, ch, "soon gone").await;
    assert!(eventually(T, || async { alice.message(root).unwrap().is_some() }).await);

    support::cut_off(&proxy, &alice).await;
    let key = alice
        .send_in_thread(ch, root, "still here", None)
        .await
        .unwrap();
    bob.delete_message(ch, root).await.unwrap();
    reconnect(&proxy, &alice).await;

    let sent_row = || alice.sent_message(key).unwrap().unwrap();
    assert!(
        eventually(T, || async { sent_row().state == DeliveryState::Sent }).await,
        "{:?}",
        sent_row().state
    );
    assert_eq!(sent_row().thread_seq, Some(seq(1)));
    assert!(
        eventually(T, || async {
            alice
                .message(root)
                .unwrap()
                .is_some_and(|m| m.body.is_empty())
        })
        .await,
        "the root is a tombstone here too"
    );
    assert_eq!(thread_bodies(&alice, ch, root), ["still here"]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_opened_thread_reads_from_the_cache_after_a_restart_offline(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let root = say(&alice, ch, "root").await;
    reply_in(&alice, ch, root, "held").await;
    alice
        .save_draft(Timeline::Thread { channel: ch, root }, "unsent thought")
        .await
        .unwrap();
    alice.shutdown().await;
    env.stop_server().await;

    let alice = ClientHandle::restore(env.config(env.origin(), "alice"))
        .await
        .unwrap()
        .expect("still signed in");
    assert_ne!(alice.connection(), ConnectionState::Online);
    assert_eq!(thread_bodies(&alice, ch, root), ["held"]);
    assert_eq!(
        alice.draft(Timeline::Thread { channel: ch, root }).unwrap(),
        "unsent thought"
    );
    assert!(alice.refresh_thread(ch, root).await.is_err(), "offline");
    assert_eq!(thread_bodies(&alice, ch, root), ["held"], "still there");
    alice.shutdown().await;
}

/// Reply `n` in the thread under `root`, also sent to the channel at `channel_seq`.
fn also_in_channel(
    root: &MessageDto,
    n: i64,
    channel_seq: i64,
    author: &UserDto,
    text: &str,
) -> MessageDto {
    MessageDto {
        seq: Some(seq(channel_seq)),
        ..reply(root, n, author, text)
    }
}

#[tokio::test]
async fn one_row_shows_in_both_timelines() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    let delta = f
        .cache
        .apply_messages(vec![
            root.clone(),
            also_in_channel(&root, 1, 2, &f.bob, "both"),
            reply(&root, 2, &f.bob, "only in the thread"),
        ])
        .await
        .unwrap();
    assert!(delta.channels.contains(&f.x));
    assert!(delta.threads.contains(&(f.x, root.id)));

    assert_eq!(bodies(&f.cache, Timeline::Channel(f.x)), ["root", "both"]);
    assert_eq!(
        bodies(&f.cache, thread_of(&root)),
        ["both", "only in the thread"]
    );
    assert_eq!(f.cache.holes(f.x).unwrap(), Vec::new(), "seqs 1 and 2 held");
}

#[tokio::test]
async fn a_pending_also_sent_reply_shows_in_both() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    f.cache.apply_messages(vec![root.clone()]).await.unwrap();
    let key = ClientMessageId::new();
    f.cache
        .enqueue_reply_also_in_channel(f.x, root.id, key, body("both"), f.me.clone(), 1)
        .await
        .unwrap();
    f.cache
        .enqueue_send_in_thread(
            f.x,
            root.id,
            ClientMessageId::new(),
            body("only in the thread"),
            f.me.clone(),
            2,
        )
        .await
        .unwrap();
    assert_eq!(bodies(&f.cache, Timeline::Channel(f.x)), ["root", "both"]);
    assert_eq!(
        bodies(&f.cache, thread_of(&root)),
        ["both", "only in the thread"]
    );
    let queued = f.cache.next_outbox(i64::MAX).unwrap();
    assert_eq!(queued.len(), 1, "one queue per thread");
    assert!(queued[0].also_in_channel);

    // Sent: still one row in each, now in its place.
    let sent = MessageDto {
        client_message_id: key,
        ..also_in_channel(&root, 1, 2, &f.me, "both")
    };
    f.cache.apply_messages(vec![sent.clone()]).await.unwrap();
    for timeline in [Timeline::Channel(f.x), thread_of(&root)] {
        let view = f.cache.open_timeline(timeline).unwrap();
        let rows = view.rows(0..view.len()).unwrap();
        let both: Vec<_> = rows.iter().filter(|r| r.body == "both").collect();
        assert_eq!(both.len(), 1, "one row in {timeline:?}");
        assert_eq!(
            (both[0].id, &both[0].state),
            (Some(sent.id), &DeliveryState::Sent)
        );
    }
    assert_eq!(f.cache.open_channel(f.x).unwrap().len(), 2);
}

/// Review of #213: a reply also sent to the channel keeps its place in both queues.
/// Queued offline as A (channel), T (thread only), B (also in the channel), C (channel):
/// B waits for A and for T, and C waits for B, so both timelines keep their order.
#[tokio::test]
async fn an_also_sent_reply_keeps_its_place_in_the_channel_queue() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    f.cache.apply_messages(vec![root.clone()]).await.unwrap();
    let keys: Vec<ClientMessageId> = (0..4).map(|_| ClientMessageId::new()).collect();
    let me = || f.me.clone();
    f.cache
        .enqueue_send(f.x, keys[0], body("A"), me(), 1)
        .await
        .unwrap();
    f.cache
        .enqueue_send_in_thread(f.x, root.id, keys[1], body("T"), me(), 2)
        .await
        .unwrap();
    f.cache
        .enqueue_reply_also_in_channel(f.x, root.id, keys[2], body("B"), me(), 3)
        .await
        .unwrap();
    f.cache
        .enqueue_send(f.x, keys[3], body("C"), me(), 4)
        .await
        .unwrap();
    let heads = |cache: &Cache| -> Vec<String> {
        let mut due: Vec<String> = (cache.next_outbox(i64::MAX).unwrap().into_iter())
            .map(|it| it.body)
            .collect();
        due.sort();
        due
    };
    let sent = |dto: MessageDto, key| MessageDto {
        client_message_id: key,
        ..dto
    };
    assert_eq!(heads(&f.cache), ["A", "T"]);
    f.cache
        .apply_messages(vec![sent(msg(f.x, 2, &f.me, "A"), keys[0])])
        .await
        .unwrap();
    assert_eq!(heads(&f.cache), ["T"], "B still waits for T in the thread");
    f.cache
        .apply_messages(vec![sent(reply(&root, 1, &f.me, "T"), keys[1])])
        .await
        .unwrap();
    assert_eq!(heads(&f.cache), ["B"], "C waits for B in the channel");
    f.cache
        .apply_messages(vec![sent(
            also_in_channel(&root, 2, 3, &f.me, "B"),
            keys[2],
        )])
        .await
        .unwrap();
    assert_eq!(heads(&f.cache), ["C"]);
    assert!(f.cache.next_outbox_due().unwrap().is_some());
}

// ---- following and unread (threads slice 6b) ------------------------------------------

fn state(root: &MessageDto, following: bool, read: i64) -> ThreadStateDto {
    ThreadStateDto {
        channel_id: root.channel_id,
        root_id: root.id,
        following,
        read_seq: seq(read),
    }
}

#[tokio::test]
async fn unread_in_a_thread_counts_others_replies_after_the_mark() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    let gone = MessageDto {
        deleted: true,
        body: String::new(),
        ..reply(&root, 4, &f.bob, "four")
    };
    f.cache
        .apply_messages(vec![
            root.clone(),
            reply(&root, 1, &f.bob, "one"),
            reply(&root, 2, &f.me, "mine"),
            reply(&root, 3, &f.bob, "three"),
            gone,
        ])
        .await
        .unwrap();
    assert_eq!(
        f.cache.thread_unread(root.id, f.me.id).unwrap(),
        0,
        "not followed"
    );
    assert!(
        f.cache
            .apply_thread_state(state(&root, true, 1))
            .await
            .unwrap()
    );
    assert_eq!(
        f.cache.thread_unread(root.id, f.me.id).unwrap(),
        1,
        "Bob's third: not your own, not a deleted one"
    );
    // An older state doesn't move the mark back.
    assert!(
        !f.cache
            .apply_thread_state(state(&root, true, 0))
            .await
            .unwrap()
    );
    assert_eq!(
        f.cache.mark_thread_read_to_newest(root.id).await.unwrap(),
        Some(seq(4))
    );
    assert_eq!(f.cache.thread_unread(root.id, f.me.id).unwrap(), 0);
    assert_eq!(
        f.cache.mark_thread_read_to_newest(root.id).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn others_replies_after_one_come_newest_first_without_yours_or_deleted_ones() {
    let f = fixture().await;
    let a = user("a");
    let (root, elsewhere) = (msg(f.x, 1, &a, "root"), msg(f.x, 2, &a, "another"));
    let gone = MessageDto {
        deleted: true,
        ..reply(&root, 5, &a, "")
    };
    let too = MessageDto {
        seq: Some(seq(3)),
        ..reply(&root, 4, &a, "newer")
    };
    let batch = vec![
        reply(&root, 1, &a, "old"),
        reply(&root, 2, &f.me, "mine"),
        reply(&root, 3, &a, "new"),
        too,
        gone,
        reply(&elsewhere, 6, &a, "elsewhere"),
    ];
    let asked = root.id;
    (f.cache.apply_messages(vec![root, elsewhere]).await).unwrap();
    f.cache.apply_messages(batch).await.unwrap();
    let bodies = |after, limit| -> Vec<String> {
        let came = (f.cache).others_replies_after(asked, f.me.id, seq(after), limit);
        came.unwrap().into_iter().map(|m| m.body).collect()
    };
    assert_eq!(bodies(1, 10), ["newer", "new"]);
    assert_eq!(bodies(1, 1), ["newer"]);
    assert_eq!(bodies(4, 10), Vec::<String>::new());
}

#[tokio::test]
async fn thread_replies_never_change_channel_unread() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    f.cache.apply_messages(vec![root.clone()]).await.unwrap();
    let before = f.cache.unread(f.x, f.me.id).unwrap();
    f.cache
        .apply_messages(vec![
            reply(&root, 1, &f.bob, "one"),
            reply(&root, 2, &f.bob, "two"),
        ])
        .await
        .unwrap();
    f.cache
        .apply_thread_state(state(&root, true, 0))
        .await
        .unwrap();
    assert_eq!(f.cache.unread(f.x, f.me.id).unwrap(), before);
}

#[tokio::test]
async fn mentions_include_thread_replies_with_their_root() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    f.cache
        .apply_messages(vec![
            root.clone(),
            reply(&root, 1, &f.bob, "@me have a look"),
        ])
        .await
        .unwrap();
    let found = f.cache.mentions(f.me.id, "me", 10, |_| false).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].message.thread_root, Some(root.id));
    assert_eq!(found[0].message.body, "@me have a look");
}

/// Review of #230: the sound checks look for the newest mention in their own place, so
/// a newer one in a thread doesn't hide an unread one in the channel, nor the reverse.
#[tokio::test]
async fn the_newest_mention_can_be_looked_up_by_place() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    let in_channel = msg(f.x, 2, &f.bob, "@me in the channel");
    let in_thread = MessageDto {
        created_at: in_channel.created_at + time::Duration::minutes(5),
        ..reply(&root, 1, &f.bob, "@me in the thread")
    };
    let elsewhere = msg(f.y, 1, &f.bob, "@me elsewhere");
    f.cache
        .apply_messages(vec![root.clone(), in_channel, in_thread, elsewhere])
        .await
        .unwrap();
    let newest = |scope| {
        let found = f
            .cache
            .mentions_in(f.me.id, "me", 1, scope, |_| false)
            .unwrap();
        found.into_iter().next().map(|m| m.message.body)
    };
    assert_eq!(
        newest(MentionScope::Anywhere).as_deref(),
        Some("@me in the thread")
    );
    assert_eq!(
        newest(MentionScope::Channel(f.x)).as_deref(),
        Some("@me in the channel"),
        "not the newer one in its thread"
    );
    assert_eq!(
        newest(MentionScope::Thread(root.id)).as_deref(),
        Some("@me in the thread")
    );
    assert_eq!(newest(MentionScope::Thread(MessageId::new())), None);
}

#[tokio::test]
async fn followed_threads_backfill_at_once() {
    let f = fixture().await;
    // Followed (a mention, say) though you never wrote in it; and one you wrote in
    // but unfollowed. Both are behind.
    let followed = msg(f.x, 1, &f.bob, "followed");
    let left = msg(f.x, 2, &f.me, "left");
    let with = |m: &MessageDto, t: ThreadDto| MessageDto {
        thread: Some(t),
        ..m.clone()
    };
    f.cache
        .apply_messages(vec![
            with(&followed, summary(&followed, 3, &[&f.bob], 1)),
            with(&left, summary(&left, 2, &[&f.bob], 1)),
        ])
        .await
        .unwrap();
    assert_eq!(
        f.cache.threads_behind(f.me.id).unwrap(),
        [(f.x, left.id)],
        "before any follow state: threads you're in"
    );
    f.cache
        .apply_thread_state(state(&followed, true, 0))
        .await
        .unwrap();
    f.cache
        .apply_thread_state(state(&left, false, 0))
        .await
        .unwrap();
    assert_eq!(
        f.cache.threads_behind(f.me.id).unwrap(),
        [(f.x, followed.id)]
    );
}

#[tokio::test]
async fn the_followed_list_replaces_what_was_held_and_counts_unread() {
    let f = fixture().await;
    let (a, b) = (msg(f.x, 1, &f.bob, "a"), msg(f.x, 2, &f.bob, "b"));
    let with = |m: &MessageDto, t: ThreadDto| MessageDto {
        thread: Some(t),
        ..m.clone()
    };
    f.cache
        .apply_messages(vec![
            with(&a, summary(&a, 1, &[&f.bob], 1)),
            with(&b, summary(&b, 2, &[&f.bob], 1)),
            reply(&b, 1, &f.bob, "b1"),
            reply(&b, 2, &f.bob, "b2"),
        ])
        .await
        .unwrap();
    f.cache
        .apply_thread_state(state(&a, true, 0))
        .await
        .unwrap();
    // The server's list says: only b, read to 1.
    let listed = FollowedThreadDto {
        root: with(&b, summary(&b, 2, &[&f.bob], 1)),
        read_seq: seq(1),
    };
    f.cache
        .replace_followed(vec![listed], &Default::default())
        .await
        .unwrap();
    let list = f.cache.followed_threads(f.me.id).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].root_id, list[0].unread), (b.id, 1));
    assert!(!f.cache.thread_follow(a.id).unwrap().unwrap().following);
}

/// Review of #230: on a server without follows, reading a thread here mustn't take
/// you out of a thread you're in (its catch-up), nor badge anything.
#[tokio::test]
async fn a_local_read_mark_keeps_you_in_a_thread() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    let with = MessageDto {
        thread: Some(summary(&root, 3, &[&f.bob], 1)),
        ..root.clone()
    };
    f.cache
        .apply_messages(vec![with, reply(&root, 1, &f.me, "mine")])
        .await
        .unwrap();
    assert_eq!(f.cache.threads_behind(f.me.id).unwrap(), [(f.x, root.id)]);
    assert_eq!(
        f.cache.mark_thread_read_to_newest(root.id).await.unwrap(),
        Some(seq(1))
    );
    assert_eq!(
        f.cache.threads_behind(f.me.id).unwrap(),
        [(f.x, root.id)],
        "still yours to catch up"
    );
    let held = f.cache.thread_follow(root.id).unwrap().unwrap();
    assert!(!held.following, "not followed by reading");
    assert_eq!(f.cache.thread_unread(root.id, f.me.id).unwrap(), 0);
}

/// Review of #230: the server lists only the newest threads you follow; a full list
/// leaves older follows alone, and threads whose state changed during the fetch keep it.
#[tokio::test]
async fn a_full_followed_list_or_a_change_meanwhile_keeps_what_it_cant_see() {
    let f = fixture().await;
    let old = msg(f.x, 1, &f.bob, "old");
    let raced = msg(f.x, 2, &f.bob, "raced");
    f.cache
        .apply_messages(vec![
            MessageDto {
                thread: Some(summary(&old, 1, &[&f.bob], 1)),
                ..old.clone()
            },
            MessageDto {
                thread: Some(summary(&raced, 1, &[&f.bob], 1)),
                ..raced.clone()
            },
        ])
        .await
        .unwrap();
    for m in [&old, &raced] {
        f.cache.apply_thread_state(state(m, true, 0)).await.unwrap();
    }
    // A full page of newer threads.
    let listed: Vec<FollowedThreadDto> = (0..yapp_protocol::http::MAX_FOLLOWED_LISTED)
        .map(|i| {
            let m = msg(f.y, i as i64 + 1, &f.bob, "newer");
            let mut t = summary(&m, 1, &[&f.bob], 1);
            t.last_reply_at = old.created_at + time::Duration::days(1);
            FollowedThreadDto {
                root: MessageDto {
                    thread: Some(t),
                    ..m
                },
                read_seq: seq(0),
            }
        })
        .collect();
    f.cache
        .replace_followed(listed, &Default::default())
        .await
        .unwrap();
    assert!(
        f.cache.thread_follow(old.id).unwrap().unwrap().following,
        "older than the oldest listed: unknown, kept"
    );
    // A short list is the whole truth, except for what changed while it was fetched.
    let meanwhile = [raced.id].into_iter().collect();
    f.cache
        .replace_followed(Vec::new(), &meanwhile)
        .await
        .unwrap();
    assert!(!f.cache.thread_follow(old.id).unwrap().unwrap().following);
    assert!(f.cache.thread_follow(raced.id).unwrap().unwrap().following);
}

/// Review of #230: a thread followed before its summary is held is listed too, last.
#[tokio::test]
async fn a_followed_thread_without_a_summary_is_listed_last() {
    let f = fixture().await;
    let known = msg(f.x, 1, &f.bob, "known");
    f.cache
        .apply_messages(vec![MessageDto {
            thread: Some(summary(&known, 1, &[&f.bob], 1)),
            ..known.clone()
        }])
        .await
        .unwrap();
    let unknown = msg(f.x, 2, &f.bob, "unknown");
    for m in [&unknown, &known] {
        f.cache.apply_thread_state(state(m, true, 0)).await.unwrap();
    }
    let listed: Vec<MessageId> = (f.cache.followed_threads(f.me.id).unwrap())
        .iter()
        .map(|t| t.root_id)
        .collect();
    assert_eq!(listed, [known.id, unknown.id]);
}

/// Slice 6b: a thread you follow counts others' replies after your read mark, on every
/// device; reading it clears that everywhere; unfollowing stops it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_followed_thread_counts_new_replies_until_read_on_every_device(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    assert!(alice.server_has_thread_follows());
    let ch = env.s.a_general;
    let root = sent(&alice, alice.send_message(ch, "lunch?").await.unwrap()).await;
    assert!(eventually(T, || async { bob.message(root).unwrap().is_some() }).await);
    assert_eq!(alice.thread_follow(root).unwrap(), None);

    let mut events = alice.events();
    sent(
        &bob,
        bob.send_in_thread(ch, root, "noon?", None).await.unwrap(),
    )
    .await;
    // Alice started it, so she follows it now; Bob's reply is unread for her.
    assert!(
        eventually(T, || async { alice.thread_unread(root).unwrap() == 1 }).await,
        "alice: {:?}",
        alice.thread_follow(root)
    );
    assert!(alice.thread_follow(root).unwrap().unwrap().following);
    assert_eq!(bob.thread_unread(root).unwrap(), 0, "his own reply");
    let listed = alice.followed_threads().unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|t| (t.root_id, t.unread))
            .collect::<Vec<_>>(),
        [(root, 1)]
    );
    let mut told = false;
    while let Ok(ev) = events.try_recv() {
        told |= ev == ClientEvent::ThreadFollowsChanged;
    }
    assert!(told, "alice's app was told");

    // Her other device fetches what she follows on connecting.
    let phone = ClientHandle::login(
        env.config(env.origin(), "alice-phone"),
        "alice",
        support::PW,
        None,
    )
    .await
    .unwrap();
    online(&phone).await;
    assert!(
        eventually(T, || async {
            phone
                .followed_threads()
                .unwrap()
                .iter()
                .any(|t| t.root_id == root)
        })
        .await
    );
    // Review of #230: a thread followed meanwhile is caught up by itself.
    assert!(
        eventually(T, || async { phone.thread_unread(root).unwrap() == 1 }).await,
        "the phone fetched the reply without opening the thread"
    );

    // Reading it on the desktop clears it on the phone too.
    alice.read_thread(ch, root).await.unwrap();
    assert_eq!(alice.thread_unread(root).unwrap(), 0);
    assert!(eventually(T, || async { phone.thread_unread(root).unwrap() == 0 }).await);

    // Unfollowed, Bob's next reply counts for nobody and her list drops it.
    let unfollows = alice.set_thread_following(ch, root, false);
    assert!(!alice.follows_thread(root), "on the click");
    assert!(alice.followed_threads().unwrap()[0].leaving);
    unfollows.await.unwrap();
    assert!(!alice.follows_thread(root));
    assert!(eventually(T, || async { alice.followed_threads().unwrap().is_empty() }).await);
    sent(
        &bob,
        bob.send_in_thread(ch, root, "1pm?", None).await.unwrap(),
    )
    .await;
    assert!(eventually(T, || async { thread_bodies(&alice, ch, root).len() == 2 }).await);
    assert_eq!(alice.thread_unread(root).unwrap(), 0);
    assert!(!alice.thread_follow(root).unwrap().unwrap().following);
    phone.shutdown().await;
}

/// It shows on the click, and goes back if the server says no (#840).
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_thread_the_server_doesnt_let_you_follow_goes_back(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let gone = MessageId::new();
    let follows = alice.set_thread_following(env.s.a_general, gone, true);
    let listed = || alice.followed_threads().unwrap();
    assert!(alice.follows_thread(gone) && listed()[0].root_id == gone);
    follows.await.unwrap_err();
    assert!(!alice.follows_thread(gone) && listed().is_empty());
}

/// Threads by keyboard: "Open the latest thread" opens the one replied to last here,
/// not one in another channel, nor a thread whose replies are all deleted.
#[tokio::test]
async fn the_latest_thread_is_the_one_replied_to_last_here() {
    let f = fixture().await;
    assert_eq!(f.cache.latest_thread(f.x).unwrap(), None);
    let (old, new) = (msg(f.x, 1, &f.bob, "old"), msg(f.x, 2, &f.bob, "new"));
    let elsewhere = msg(f.y, 1, &f.bob, "elsewhere");
    let emptied = msg(f.x, 3, &f.bob, "emptied");
    let mut gone = summary(&emptied, 0, &[], 1);
    gone.last_reply_at = emptied.created_at + time::Duration::hours(2);
    let mut later = summary(&new, 1, &[&f.bob], 1);
    later.last_reply_at = new.created_at + time::Duration::hours(1);
    let mut latest_elsewhere = summary(&elsewhere, 1, &[&f.bob], 1);
    latest_elsewhere.last_reply_at = elsewhere.created_at + time::Duration::hours(3);
    let with = |m: &MessageDto, t: ThreadDto| MessageDto {
        thread: Some(t),
        ..m.clone()
    };
    f.cache
        .apply_messages(vec![
            with(&old, summary(&old, 2, &[&f.bob], 1)),
            with(&new, later),
            with(&elsewhere, latest_elsewhere),
            with(&emptied, gone),
        ])
        .await
        .unwrap();
    assert_eq!(f.cache.latest_thread(f.x).unwrap(), Some(new.id));
    assert_eq!(f.cache.latest_thread(f.y).unwrap(), Some(elsewhere.id));
    // Review of #221: a newer thread whose root isn't held here (only its summary came)
    // isn't the one: the action would find nothing to open.
    let unheld = msg(f.x, 9, &f.bob, "not held");
    let mut newest = summary(&unheld, 1, &[&f.bob], 1);
    newest.last_reply_at = unheld.created_at + time::Duration::hours(5);
    f.cache.apply_thread(newest).await.unwrap();
    assert_eq!(f.cache.latest_thread(f.x).unwrap(), Some(new.id));
}

/// The tombstone of `m`, as the server sends it after a delete at `rev`.
fn deleted(m: &MessageDto, rev: u64) -> MessageDto {
    MessageDto {
        body: String::new(),
        deleted: true,
        rev,
        ..m.clone()
    }
}

/// Slice 7: a deleted root with replies stays in the channel, as "Message deleted" with
/// its summary line, so its thread can still be opened.
#[tokio::test]
async fn a_deleted_root_with_replies_stays_in_the_channel_view() {
    let f = fixture().await;
    let root = msg(f.x, 1, &f.bob, "root");
    let next = msg(f.x, 2, &f.bob, "next");
    f.cache
        .apply_messages(vec![root.clone(), next, reply(&root, 1, &f.me, "mine")])
        .await
        .unwrap();
    f.cache
        .apply_thread(summary(&root, 1, &[&f.me], 1))
        .await
        .unwrap();
    f.cache
        .apply_messages(vec![deleted(&root, 2)])
        .await
        .unwrap();
    let view = f.cache.open_channel(f.x).unwrap();
    assert_eq!(view.len(), 2);
    let rows = view.rows(0..2).unwrap();
    assert!(rows[0].deleted && rows[0].body.is_empty());
    assert_eq!(rows[0].thread.as_ref().map(|t| t.reply_count), Some(1));
    assert!(!rows[1].deleted);
    // Its thread still opens with the root (deleted) and the reply.
    assert_eq!(bodies(&f.cache, thread_of(&root)), ["mine"]);
    assert!(f.cache.message(root.id).unwrap().unwrap().deleted);
}

/// Slice 7: without replies (none ever, or all deleted since) a deleted root goes, as
/// any deleted message does.
#[tokio::test]
async fn a_deleted_root_without_replies_does_not() {
    let f = fixture().await;
    let lone = msg(f.x, 1, &f.bob, "lone");
    let emptied = msg(f.x, 2, &f.bob, "emptied");
    f.cache
        .apply_messages(vec![lone.clone(), emptied.clone()])
        .await
        .unwrap();
    f.cache
        .apply_thread(summary(&emptied, 0, &[], 3))
        .await
        .unwrap();
    f.cache
        .apply_messages(vec![deleted(&lone, 4), deleted(&emptied, 5)])
        .await
        .unwrap();
    assert_eq!(f.cache.open_channel(f.x).unwrap().len(), 0);
}
