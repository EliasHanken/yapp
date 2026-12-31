//! Stepping from image to image through a channel or a thread (#147): the held ones
//! first, then history loaded back from the server.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use time::macros::datetime;
use yapp_client_core::cache::{Cache, MessageView, Timeline};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, MoreImages, Toward};
use yapp_domain::{
    AttachmentId, ChannelId, ClientMessageId, MessageBody, MessageId, Role, Seq, UserId,
    WorkspaceId,
};
use yapp_protocol::http::{
    AttachmentDto, ChannelDto, ImageInfo, MessageDto, ThreadDto, UserDto, WorkspaceDto,
};

const T: Duration = support::PATIENCE;

/// A valid 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn seq(n: i64) -> Seq {
    Seq::try_from(n).unwrap()
}

fn picture(name: &str) -> AttachmentDto {
    AttachmentDto {
        id: AttachmentId::new(),
        name: name.into(),
        size: 1,
        content_type: "image/png".into(),
        image: Some(ImageInfo {
            width: 4,
            height: 3,
        }),
        sticker: false,
        voice: None,
        video: None,
    }
}

fn person(name: &str) -> UserDto {
    UserDto {
        id: UserId::new(),
        username: name.into(),
        display_name: name.into(),
        avatar: None,
        bot: false,
    }
}

/// Message `n` of `channel`, with `files`.
fn message(channel: ChannelId, n: i64, files: Vec<AttachmentDto>) -> MessageDto {
    MessageDto {
        forum_post: None,
        forwarded: None,
        components: Vec::new(),
        id: MessageId::new(),
        channel_id: channel,
        seq: Some(seq(n)),
        author: person("mira"),
        client_message_id: ClientMessageId::new(),
        body: format!("m{n}"),
        created_at: datetime!(2026-12-15 10:00:00 UTC) + time::Duration::seconds(n),
        edited_at: None,
        deleted: false,
        rev: 0,
        attachments: files,
        reply_to: None,
        reactions: None,
        gif: None,
        call: None,
        thread_root: None,
        thread_seq: None,
        thread: None,
        poll: None,
        play: None,
        silent: false,
        link_cards: None,
        event: None,
    }
}

fn names(rows: &[MessageView]) -> Vec<&str> {
    (rows.iter().flat_map(|r| &r.attachments))
        .map(|f| f.name.as_str())
        .collect()
}

/// A cache with one channel, holding nothing yet.
async fn cache() -> (tempfile::TempDir, Cache, ChannelId) {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
    let (ws, channel) = (WorkspaceId::new(), ChannelId::new());
    let general = ChannelDto {
        id: channel,
        workspace_id: ws,
        name: "general".into(),
        kind: yapp_domain::ChannelKind::Public,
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
    let home = WorkspaceDto {
        id: ws,
        name: "Home".into(),
        role: Role::Member,
        sign_up_allowed: false,
        channels: vec![general],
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
        youtube_cards_off: false,
        games_off: false,
        kept_out: Vec::new(),
        soundboard: false,
        tone: Default::default(),
        look: Default::default(),
        standing: None,
        sections: Vec::new(),
    };
    cache
        .upsert_directory(vec![home], Vec::new())
        .await
        .unwrap();
    (dir, cache, channel)
}

#[tokio::test]
async fn the_nearest_messages_with_images_come_in_the_lists_order() {
    let (_dir, cache, ch) = cache().await;
    let sticker = AttachmentDto {
        sticker: true,
        ..picture("wave.png")
    };
    let notes = AttachmentDto {
        image: None,
        ..picture("notes.pdf")
    };
    let mut gone = message(ch, 6, vec![]);
    gone.deleted = true;
    let messages = vec![
        message(ch, 1, vec![picture("a.png")]),
        message(ch, 2, vec![picture("b.png")]),
        message(ch, 3, vec![sticker]),
        message(ch, 4, vec![notes, picture("c.png")]),
        message(ch, 5, vec![]),
        gone,
        message(ch, 7, vec![picture("d.png")]),
        message(ch, 8, vec![picture("e.png")]),
    ];
    cache.apply_messages(messages).await.unwrap();
    let find = |toward, from, limit| {
        let here = Timeline::Channel(ch);
        cache
            .rows_with_images(here, toward, seq(from), None, limit)
            .unwrap()
    };
    let older = find(Toward::Older, 7, 2);
    assert_eq!(names(&older), ["b.png", "notes.pdf", "c.png"]);
    assert_eq!(names(&find(Toward::Older, 2, 9)), ["a.png"]);
    assert_eq!(names(&find(Toward::Newer, 4, 1)), ["d.png"], "the nearest");
    assert_eq!(names(&find(Toward::Newer, 4, 9)), ["d.png", "e.png"]);
    assert!(find(Toward::Newer, 8, 9).is_empty());
}

#[tokio::test]
async fn a_threads_images_are_its_own() {
    let (_dir, cache, ch) = cache().await;
    let root = message(ch, 1, vec![picture("root.png")]);
    let reply = |n, name| MessageDto {
        seq: None,
        thread_root: Some(root.id),
        thread_seq: Some(seq(n)),
        ..message(ch, n, vec![picture(name)])
    };
    let summary = ThreadDto {
        root_id: root.id,
        channel_id: ch,
        last_seq: seq(2),
        reply_count: 2,
        last_reply_at: root.created_at,
        repliers: vec![],
        rev: 1,
    };
    let (one, two) = (reply(1, "one.png"), reply(2, "two.png"));
    let with_summary = MessageDto {
        thread: Some(summary),
        ..root.clone()
    };
    cache
        .apply_messages(vec![with_summary, one, two])
        .await
        .unwrap();
    let thread = Timeline::Thread {
        channel: ch,
        root: root.id,
    };
    let rows = |timeline| {
        cache
            .rows_with_images(timeline, Toward::Older, seq(9), None, 9)
            .unwrap()
    };
    assert_eq!(names(&rows(thread)), ["one.png", "two.png"]);
    assert_eq!(names(&rows(Timeline::Channel(ch))), ["root.png"]);
}

#[tokio::test]
async fn a_stretch_held_ends_at_the_first_message_that_isnt() {
    let (_dir, cache, ch) = cache().await;
    let root = message(ch, 1, vec![]);
    let replies = [1, 2, 5].map(|n| MessageDto {
        seq: None,
        thread_root: Some(root.id),
        thread_seq: Some(seq(n)),
        ..message(ch, n, vec![])
    });
    let mut deleted = message(ch, 3, vec![]);
    deleted.deleted = true;
    let mut messages = vec![root.clone(), message(ch, 2, vec![]), deleted];
    messages.extend([message(ch, 7, vec![]), message(ch, 8, vec![])]);
    messages.extend(replies);
    cache.apply_messages(messages).await.unwrap();
    let thread = Timeline::Thread {
        channel: ch,
        root: root.id,
    };
    let edge = |timeline, toward, from| cache.stretch_edge(timeline, toward, seq(from)).unwrap();
    let end = |timeline, from| edge(timeline, Toward::Newer, from);
    let start = |timeline, from| edge(timeline, Toward::Older, from);
    let channel = Timeline::Channel(ch);
    assert_eq!(end(channel, 1), Some(seq(3)), "a deleted one is held");
    assert_eq!(end(channel, 7), Some(seq(8)));
    assert_eq!(end(thread, 1), Some(seq(2)));
    assert_eq!(start(channel, 8), Some(seq(7)));
    assert_eq!(start(channel, 3), Some(seq(1)));
    assert_eq!(start(thread, 5), Some(seq(5)));
}

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// `count` messages from Alice without files, as the server stores them.
async fn chatter(env: &Env, count: usize) {
    for i in 0..count {
        yapp_server::messaging::post_message(
            &env.pool,
            env.s.alice,
            env.s.a_general,
            ClientMessageId::new(),
            MessageBody::parse(&format!("filler {i}")).unwrap(),
        )
        .await
        .unwrap();
    }
}

/// Alice sends an image called `name`, and it reaches the server.
async fn send_image(env: &Env, alice: &ClientHandle, name: &str) {
    let path = env.dir.path().join(name);
    std::fs::write(&path, PNG).unwrap();
    let ch = env.s.a_general;
    let file = alice.upload_attachment(ch, &path).await.unwrap();
    let key = alice
        .send_message_with(ch, "look", vec![file])
        .await
        .unwrap();
    let sent = || async { (alice.sent_message(key).unwrap()).is_some_and(|m| m.seq.is_some()) };
    assert!(eventually(T, sent).await);
}

/// Bob, once he holds the newest page of `#general`.
async fn bob_with_newest(env: &Env) -> ClientHandle {
    let bob = env.client("bob").await;
    online(&bob).await;
    let ch = env.s.a_general;
    let held = || async { !bob.open_channel(ch).unwrap().is_empty() };
    if !eventually(Duration::from_millis(500), held).await {
        bob.load_older(ch).await.unwrap();
    }
    bob
}

/// The start of what `bob` holds without a gap.
fn start(env: &Env, bob: &ClientHandle) -> Seq {
    let cursor = bob.cache_for_tests().older_cursor(env.s.a_general);
    cursor.unwrap().expect("there's more on the server")
}

async fn older(env: &Env, c: &ClientHandle, from: Seq, pages: usize) -> MoreImages {
    let here = Timeline::Channel(env.s.a_general);
    (c.more_images(here, Toward::Older, Some(from), pages, |_| true)
        .await)
        .unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_image_before_what_is_held_is_loaded_when_asked_for(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    send_image(&env, &alice, "cat.png").await;
    chatter(&env, 150).await;
    let bob = bob_with_newest(&env).await;
    let newest = seq(151);

    let held = older(&env, &bob, newest, 0).await;
    assert!(held.rows.is_empty(), "only what's here, unless asked");
    assert!(!held.end, "and it says there may be more");

    let found = older(&env, &bob, newest, 5).await;
    assert_eq!(names(&found.rows), ["cat.png"]);
    let first = found.rows[0].seq.unwrap();
    let none = older(&env, &bob, first, 5).await;
    assert!(none.rows.is_empty() && none.end, "the channel's start");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn looking_back_stops_after_the_pages_asked_for_and_goes_on_from_there(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    send_image(&env, &alice, "cat.png").await;
    chatter(&env, 250).await;
    let bob = bob_with_newest(&env).await;
    let before = start(&env, &bob);

    let some = older(&env, &bob, seq(251), 1).await;
    assert!(
        some.rows.is_empty() && !some.end,
        "none yet, but not the end"
    );
    assert!(start(&env, &bob) < before, "it did load a page");
    let found = older(&env, &bob, seq(251), 5).await;
    assert_eq!(names(&found.rows), ["cat.png"]);
}

/// Bob, holding the newest page of `#general` and, of those before, only `places`.
async fn bob_with_newest_and(env: &Env, alice: &ClientHandle, places: &[i64]) -> ClientHandle {
    let ch = env.s.a_general;
    let view = alice.open_channel(ch).unwrap();
    let theirs = view.rows(0..view.len()).unwrap();
    let old = theirs.iter().filter_map(|row| {
        let place = row.seq?.get();
        let mut old = message(ch, place, row.attachments.clone());
        old.id = row.id?;
        places.contains(&place).then_some(old)
    });
    let old: Vec<_> = old.collect();
    assert_eq!(old.len(), places.len());
    let bob = bob_with_newest(env).await;
    (bob.cache_for_tests().apply_messages(old).await).unwrap();
    bob
}

/// Held rows can lie beyond a stretch that isn't here (an older visit's): stepping to
/// them would pass over the images in between.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_image_across_a_gap_waits_for_those_in_the_gap(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    send_image(&env, &alice, "first.png").await;
    send_image(&env, &alice, "in the gap.png").await;
    chatter(&env, 150).await;
    let bob = bob_with_newest_and(&env, &alice, &[1]).await;

    let held = older(&env, &bob, seq(152), 0).await;
    assert!(held.rows.is_empty() && !held.end);
    let found = older(&env, &bob, seq(152), 5).await;
    assert_eq!(names(&found.rows), ["first.png", "in the gap.png"]);
}

/// The other way too: from before the gap, the images in it are the next ones.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn going_newer_across_a_gap_stops_at_the_images_in_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    send_image(&env, &alice, "first.png").await;
    send_image(&env, &alice, "in the gap.png").await;
    chatter(&env, 250).await;
    send_image(&env, &alice, "last.png").await;
    let bob = bob_with_newest_and(&env, &alice, &[1]).await;
    let here = Timeline::Channel(env.s.a_general);
    let newer = async |from, pages| {
        let looked = bob.more_images(here, Toward::Newer, Some(seq(from)), pages, |_| true);
        looked.await.unwrap()
    };

    let held = newer(1, 0).await;
    assert!(held.rows.is_empty(), "not the ones across it");
    assert!(!held.end, "and it says there may be more");
    let found = newer(1, 5).await;
    assert_eq!(names(&found.rows), ["in the gap.png"]);
    assert!(!found.end, "the gap isn't all here yet");
    let found = newer(2, 5).await;
    assert_eq!(names(&found.rows), ["last.png"]);
    assert!(found.end);
}

/// Older again from below a gap: the history before that message, not before the newest.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn going_older_from_below_a_gap_looks_there(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    send_image(&env, &alice, "first.png").await;
    send_image(&env, &alice, "second.png").await;
    chatter(&env, 150).await;
    send_image(&env, &alice, "below the gap.png").await;
    chatter(&env, 150).await;
    let bob = bob_with_newest_and(&env, &alice, &[1, 153]).await;
    let newest = start(&env, &bob);

    let held = older(&env, &bob, seq(153), 0).await;
    assert!(held.rows.is_empty(), "not the one across the next gap");
    assert!(!held.end);
    let some = older(&env, &bob, seq(153), 1).await;
    assert!(some.rows.is_empty() && !some.end, "a page of chatter");
    let here = Timeline::Channel(env.s.a_general);
    let cache = bob.cache_for_tests();
    let edge = cache.stretch_edge(here, Toward::Older, seq(153)).unwrap();
    assert_eq!(edge, Some(seq(53)), "the page before it");
    assert_eq!(start(&env, &bob), newest, "nothing before the newest");
    let found = older(&env, &bob, seq(153), 5).await;
    assert_eq!(names(&found.rows), ["first.png", "second.png"]);
    assert!(found.end, "the channel's start");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn messages_not_shown_are_passed_over(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    for name in ["one.png", "two.png", "three.png"] {
        send_image(&env, &alice, name).await;
    }
    let here = Timeline::Channel(env.s.a_general);
    let shown = |m: &MessageView| names(std::slice::from_ref(m)) != ["two.png"];
    let older = (alice
        .more_images(here, Toward::Older, Some(seq(3)), 0, shown)
        .await)
        .unwrap();
    assert_eq!(names(&older.rows), ["one.png"]);
    assert!(older.end);
    let newer = (alice
        .more_images(here, Toward::Newer, Some(seq(1)), 0, shown)
        .await)
        .unwrap();
    assert_eq!(names(&newer.rows), ["three.png"]);
    assert!(newer.end);
    // From a message still being sent, which has no place yet: after all of them.
    let all = (alice
        .more_images(here, Toward::Older, None, 0, |_| true)
        .await)
        .unwrap();
    assert_eq!(names(&all.rows), ["one.png", "two.png", "three.png"]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn looking_back_without_the_server_says_so(pool: PgPool) {
    let mut env = Env::new(pool).await;
    chatter(&env, 150).await;
    let bob = bob_with_newest(&env).await;
    env.stop_server().await;
    let here = Timeline::Channel(env.s.a_general);
    let tried = bob
        .more_images(here, Toward::Older, Some(seq(150)), 5, |_| true)
        .await;
    assert!(matches!(tried, Err(ClientError::Network(_))), "{tried:?}");
}
