#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use time::macros::datetime;
use url::Url;
use yapp_client_core::ClientError;
use yapp_client_core::cache::{AppliedDelta, Cache, DeliveryState, MessageQuery, Timeline};
use yapp_client_core::paths::cache_path;
use yapp_domain::{
    AttachmentId, ChannelId, ChannelKind, ClientMessageId, Level, MessageBody, MessageId, Power,
    ProfileImageId, ReactionEmoji, Role, Seq, Standing, Switch, UserId, WorkspaceId,
};
use yapp_protocol::gateway::ReactionChange;
use yapp_protocol::http::{
    AttachmentDto, ChannelDto, MessageDto, ReactionDto, UserDto, WorkspaceDto,
};
use yapp_protocol::interactions::{CardDto, ComponentDto};
use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardState, LinkCardsChange};
use yapp_protocol::roles::StandingDto;
use yapp_protocol::voice_messages::{FILE_NAME, VoiceDto, Waveform};
use yapp_protocol::widgets::WidgetNode;

struct Fx {
    _dir: tempfile::TempDir,
    cache: Cache,
    ws: WorkspaceId,
    x: ChannelId,
    y: ChannelId,
    me: UserDto,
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

fn msg(ch: ChannelId, n: i64, author: &UserDto, body: &str) -> MessageDto {
    MessageDto {
        forum_post: None,
        forwarded: None,
        components: Vec::new(),
        id: MessageId::new(),
        channel_id: ch,
        seq: Some(seq(n)),
        author: author.clone(),
        client_message_id: ClientMessageId::new(),
        body: body.into(),
        created_at: datetime!(2026-12-13 10:00:00 UTC) + time::Duration::seconds(n),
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
        silent: false,
        link_cards: None,
    }
}

async fn fixture() -> Fx {
    fixture_in(tempfile::tempdir().unwrap()).await
}

async fn fixture_in(dir: tempfile::TempDir) -> Fx {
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
                youtube_cards_off: false,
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
        _dir: dir,
        cache,
        ws,
        x,
        y,
        me: user("me"),
    }
}

#[tokio::test]
async fn apply_is_idempotent() {
    let f = fixture().await;
    let a = user("a");
    let batch: Vec<_> = (1..=10)
        .map(|n| msg(f.x, n, &a, &format!("m{n}")))
        .collect();
    let d1 = f.cache.apply_messages(batch.clone()).await.unwrap();
    let d2 = f.cache.apply_messages(batch).await.unwrap();
    assert_eq!(d1.inserted, 10);
    assert_eq!(d2.inserted, 0);
    assert_eq!(f.cache.open_channel(f.x).unwrap().len(), 10);
}

#[tokio::test]
async fn a_bot_stays_a_bot_in_the_cache() {
    let f = fixture().await;
    let bot = UserDto {
        bot: true,
        ..user("poll-bot")
    };
    let person = user("a");
    let asked = msg(f.x, 1, &bot, "Lunch? Pizza or sushi");
    let mut answer = msg(f.x, 2, &person, "pizza");
    answer.reply_to = Some(yapp_protocol::http::ReplyRef {
        id: asked.id,
        seq: asked.seq,
        thread_seq: None,
    });
    f.cache.apply_messages(vec![asked, answer]).await.unwrap();
    let rows = f.cache.open_channel(f.x).unwrap().rows(0..2).unwrap();
    assert_eq!(
        rows.iter().map(|m| m.author.bot).collect::<Vec<_>>(),
        [true, false]
    );
    let quoted = rows[1].reply_to.as_ref().unwrap().held.as_ref().unwrap();
    assert!(quoted.author.bot, "quoted, still a bot");
    assert_eq!(f.cache.user(bot.id).unwrap().unwrap(), bot);
    assert!(!f.cache.user(person.id).unwrap().unwrap().bot);
}

/// Your own pending row shows you as the cache knows you now (your picture, your
/// name), never the older copy signed in with: sending doesn't flash your initials
/// until the server's echo puts your picture back.
#[tokio::test]
async fn a_pending_row_shows_you_as_you_are_now() {
    let f = fixture().await;
    let now = UserDto {
        avatar: Some(ProfileImageId::new()),
        display_name: "Me, renamed".into(),
        ..f.me.clone()
    };
    f.cache.store_user(now.clone()).await.unwrap();
    let signed_in_with = f.me.clone(); // no picture yet back then
    f.cache
        .enqueue_send(
            f.x,
            ClientMessageId::new(),
            MessageBody::parse("hi").unwrap(),
            signed_in_with,
            1,
        )
        .await
        .unwrap();
    let row = &f.cache.open_channel(f.x).unwrap().rows(0..1).unwrap()[0];
    assert_eq!(row.state, DeliveryState::Pending);
    assert_eq!(row.author, now);
    assert_eq!(
        f.cache.user(f.me.id).unwrap(),
        Some(now),
        "and the cache keeps it"
    );
}

/// A list asked for before someone changed has them as they were: it takes nothing back.
#[tokio::test]
async fn an_older_list_doesnt_undo_a_change() {
    let f = fixture().await;
    let named = |name: &str| UserDto {
        display_name: name.into(),
        ..f.me.clone()
    };
    let name = || f.cache.user(f.me.id).unwrap().unwrap().display_name;
    let before = std::time::Instant::now();
    f.cache.store_user(named("New")).await.unwrap();
    let learned = f.cache.learn_users(vec![named("Old")], before).await;
    assert_eq!((learned.unwrap(), name()), (Vec::new(), "New".into()));

    let after = std::time::Instant::now();
    let learned = f.cache.learn_users(vec![named("Newer")], after).await;
    assert_eq!((learned.unwrap(), name()), (vec![f.me.id], "Newer".into()));
}

/// Until the cache knows you, the copy you signed in with stands in.
#[tokio::test]
async fn a_first_send_stores_you() {
    let f = fixture().await;
    f.cache
        .enqueue_send(
            f.x,
            ClientMessageId::new(),
            MessageBody::parse("hi").unwrap(),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    let row = &f.cache.open_channel(f.x).unwrap().rows(0..1).unwrap()[0];
    assert_eq!(row.author, f.me);
}

#[tokio::test]
async fn pending_reconciles_to_sent_by_client_message_id() {
    let f = fixture().await;
    let k = ClientMessageId::new();
    let local = f
        .cache
        .enqueue_send(
            f.x,
            k,
            MessageBody::parse("hello").unwrap(),
            f.me.clone(),
            1_000,
        )
        .await
        .unwrap();
    let view = f.cache.open_channel(f.x).unwrap();
    let rows = view.rows(0..1).unwrap();
    assert_eq!(rows[0].state, DeliveryState::Pending);
    assert_eq!(rows[0].local_id, local);
    let mut m = msg(f.x, 1, &f.me, "hello");
    m.client_message_id = k;
    f.cache.apply_messages(vec![m.clone()]).await.unwrap();
    let view = f.cache.open_channel(f.x).unwrap();
    assert_eq!(view.len(), 1, "reconciled in place, not duplicated");
    let row = &view.rows(0..1).unwrap()[0];
    assert_eq!(row.state, DeliveryState::Sent);
    assert_eq!(row.seq, Some(seq(1)));
    assert_eq!(row.id, Some(m.id));
    assert_eq!(row.local_id, local);
    assert!(
        f.cache.next_outbox(i64::MAX).unwrap().is_empty(),
        "outbox row removed"
    );
}

/// Two look at a channel over and over while messages are sent there, one opening it anew and
/// one refreshing it: what was written is always there, being sent or sent.
#[tokio::test]
async fn a_message_stays_in_view_as_it_goes_from_being_sent_to_sent() {
    const MESSAGES: usize = 500;
    let f = fixture().await;
    let written = Arc::new(AtomicUsize::new(0));
    let times_missing = |anew: bool| {
        let (cache, x, written) = (f.cache.clone(), f.x, written.clone());
        std::thread::spawn(move || {
            let mut view = cache.open_channel(x).unwrap();
            let mut missing = 0;
            loop {
                let at_least = written.load(Ordering::SeqCst);
                match anew {
                    true => view = cache.open_channel(x).unwrap(),
                    false => view.refresh().unwrap(),
                }
                missing += usize::from(view.len() < at_least);
                if at_least == MESSAGES {
                    return missing;
                }
            }
        })
    };
    let (opening, refreshing) = (times_missing(true), times_missing(false));
    for n in 1..=MESSAGES {
        let sent = msg(f.x, n as i64, &f.me, "hi");
        let (key, body) = (sent.client_message_id, MessageBody::parse("hi").unwrap());
        (f.cache.enqueue_send(f.x, key, body, f.me.clone(), 0).await).unwrap();
        written.store(n, Ordering::SeqCst);
        f.cache.apply_messages(vec![sent]).await.unwrap();
    }
    let missing = (opening.join().unwrap(), refreshing.join().unwrap());
    assert_eq!(missing, (0, 0), "times it was gone: opened, refreshed");
}

#[tokio::test]
async fn contiguous_seq_stops_at_hole_and_advances_when_filled() {
    let f = fixture().await;
    let a = user("a");
    f.cache
        .apply_messages([1, 2, 3, 5].iter().map(|n| msg(f.x, *n, &a, "b")).collect())
        .await
        .unwrap();
    assert_eq!(f.cache.resume_map().unwrap()[&f.x], seq(3));
    f.cache
        .apply_messages(vec![msg(f.x, 4, &a, "b")])
        .await
        .unwrap();
    assert_eq!(f.cache.resume_map().unwrap()[&f.x], seq(5));
}

#[tokio::test]
async fn holes_are_reported() {
    let f = fixture().await;
    let a = user("a");
    f.cache
        .apply_messages(
            [1, 2, 3, 5, 9]
                .iter()
                .map(|n| msg(f.x, *n, &a, "b"))
                .collect(),
        )
        .await
        .unwrap();
    assert_eq!(
        f.cache.holes(f.x).unwrap(),
        vec![seq(4)..=seq(4), seq(6)..=seq(8)]
    );
    assert!(f.cache.holes(f.y).unwrap().is_empty());
}

/// Far behind, only the newest page is held: the messages between where you had read and
/// that page count as unread, once each, also while older pages come in.
#[tokio::test]
async fn unread_history_is_counted_once_as_it_loads_back() {
    let f = fixture().await;
    let a = user("a");
    let page = |r: std::ops::RangeInclusive<i64>| r.map(|n| msg(f.x, n, &a, "m")).collect();
    f.cache.apply_messages(page(1..=3)).await.unwrap();
    f.cache.set_read(f.x, seq(3)).await.unwrap();
    f.cache
        .adopt_latest_page(Timeline::Channel(f.x), page(41..=60))
        .await
        .unwrap();
    assert_eq!(f.cache.unread(f.x, f.me.id).unwrap(), 57);
    assert!(
        !f.cache.holds_unread(f.x, f.me.id).unwrap(),
        "4 to 40 aren't here"
    );
    f.cache.apply_messages(page(21..=40)).await.unwrap();
    assert_eq!(
        f.cache.unread(f.x, f.me.id).unwrap(),
        57,
        "no more than there are"
    );
    assert!(!f.cache.holds_unread(f.x, f.me.id).unwrap());
    f.cache.apply_messages(page(4..=20)).await.unwrap();
    assert_eq!(f.cache.unread(f.x, f.me.id).unwrap(), 57);
    assert!(f.cache.holds_unread(f.x, f.me.id).unwrap(), "back to 4");
}

/// The server has said that there's more than has come: what's unread isn't all counted.
#[tokio::test]
async fn a_channel_is_still_catching_up_until_its_newest_messages_are_here() {
    let f = fixture().await;
    let a = user("a");
    let page = |r: std::ops::RangeInclusive<i64>| r.map(|n| msg(f.x, n, &a, "m")).collect();
    let behind = || f.cache.still_catching_up().unwrap();
    assert!(behind().is_empty());
    f.cache.apply_messages(page(1..=2)).await.unwrap();
    f.cache.apply_messages(page(5..=5)).await.unwrap();
    assert_eq!(behind(), [f.x].into(), "3 and 4 are on their way");
    f.cache.apply_messages(page(3..=4)).await.unwrap();
    assert!(behind().is_empty());
    f.cache.apply_messages(page(7..=7)).await.unwrap();
    f.cache.set_read(f.x, seq(7)).await.unwrap();
    assert!(behind().is_empty(), "read on another device");
}

/// What waits in a conversation: not what's silent, or by someone blocked.
#[tokio::test]
async fn what_waits_leaves_out_silent_ones_and_who_you_blocked() {
    let f = fixture().await;
    let (a, b) = (user("a"), user("b"));
    let (group, dm) = (ChannelId::new(), ChannelId::new());
    let direct = |id, others: &[&UserDto]| -> yapp_protocol::http::DirectDto {
        let members: Vec<&UserDto> = [&f.me].into_iter().chain(others.iter().copied()).collect();
        let dto = serde_json::json!({
            "id": id, "members": members, "latest_seq": 1, "last_read_seq": 1,
        });
        serde_json::from_value(dto).unwrap()
    };
    let directs = vec![direct(group, &[&a, &b]), direct(dm, &[&a])];
    f.cache.upsert_directory(Vec::new(), directs).await.unwrap();
    let silent = MessageDto {
        silent: true,
        ..msg(group, 4, &b, "psst")
    };
    let said = vec![msg(group, 2, &a, "1"), msg(group, 3, &b, "2"), silent];
    f.cache.apply_messages(said).await.unwrap();
    // Far behind in the other: only the newest page is here.
    let page = vec![msg(dm, 41, &a, "hm")];
    (f.cache.adopt_latest_page(Timeline::Channel(dm), page))
        .await
        .unwrap();
    let nobody = |_: UserId| false;
    let blocked = |user: UserId| user == a.id;
    let waits = |channel, off: &dyn Fn(UserId) -> bool| {
        let alone = f.cache.waiting(channel, f.me.id, off).unwrap();
        let all = f.cache.directs(f.me.id, off).unwrap();
        let listed = all.iter().find(|d| d.id == channel).unwrap();
        assert_eq!(listed.waiting, alone, "listed as counted alone");
        (listed.unread, alone)
    };
    assert_eq!(waits(group, &nobody), (3, 2));
    assert_eq!(waits(group, &blocked), (3, 1));
    assert_eq!(waits(dm, &nobody), (40, 40));
    assert_eq!(waits(dm, &blocked), (40, 0), "nor what isn't here");
}

#[tokio::test]
async fn a_view_finds_the_first_row_after_a_seq() {
    let f = fixture().await;
    let a = user("a");
    f.cache
        .apply_messages([1, 2, 5, 6].map(|n| msg(f.x, n, &a, "m")).into())
        .await
        .unwrap();
    let view = f.cache.open_channel(f.x).unwrap();
    assert_eq!(view.first_after(Seq::ZERO), Some(0));
    assert_eq!(view.first_after(seq(2)), Some(2), "past what isn't held");
    assert_eq!(view.first_after(seq(6)), None, "nothing newer");
    assert_eq!(view.seq_at(2), Some(seq(5)));
    assert_eq!(view.seq_at(4), None);
}

#[tokio::test]
async fn adopting_a_latest_page_does_not_create_holes_below_it() {
    let f = fixture().await;
    let a = user("a");
    f.cache
        .apply_messages((1..=3).map(|n| msg(f.x, n, &a, "old")).collect())
        .await
        .unwrap();
    // Far behind: server says reset; client adopts the newest page 551..=600.
    f.cache
        .adopt_latest_page(
            Timeline::Channel(f.x),
            (551..=600).map(|n| msg(f.x, n, &a, "new")).collect(),
        )
        .await
        .unwrap();
    assert!(
        f.cache.holes(f.x).unwrap().is_empty(),
        "history below the page is not a hole"
    );
    assert_eq!(f.cache.resume_map().unwrap()[&f.x], seq(600));
    assert_eq!(
        f.cache.open_channel(f.x).unwrap().len(),
        53,
        "old cache is kept"
    );
    assert_eq!(
        f.cache.older_cursor(f.x).unwrap(),
        Some(seq(551)),
        "scrolling up fetches before the top segment"
    );
    f.cache
        .apply_messages((501..=550).map(|n| msg(f.x, n, &a, "back")).collect())
        .await
        .unwrap();
    assert_eq!(f.cache.older_cursor(f.x).unwrap(), Some(seq(501)));
    f.cache
        .apply_messages((4..=500).map(|n| msg(f.x, n, &a, "back")).collect())
        .await
        .unwrap();
    assert_eq!(f.cache.older_cursor(f.x).unwrap(), None, "reached seq 1");
}

#[tokio::test]
async fn a_message_waits_its_turn_while_another_program_writes() {
    let f = fixture().await;
    let path = f._dir.path().join("c.sqlite3");
    let (writing, started) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        writing.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        conn.execute_batch("COMMIT").unwrap();
    });
    started.recv().unwrap();
    let body = MessageBody::parse("hello").unwrap();
    let queued = (f.cache)
        .enqueue_send(f.x, ClientMessageId::new(), body, f.me.clone(), 10)
        .await;
    other.join().unwrap();
    queued.expect("queued once the other was done");
}

#[tokio::test]
async fn outbox_fifo_per_channel() {
    let f = fixture().await;
    let body = |s: &str| MessageBody::parse(s).unwrap();
    let x1 = f
        .cache
        .enqueue_send(f.x, ClientMessageId::new(), body("x1"), f.me.clone(), 10)
        .await
        .unwrap();
    let _x2 = f
        .cache
        .enqueue_send(f.x, ClientMessageId::new(), body("x2"), f.me.clone(), 11)
        .await
        .unwrap();
    let y1 = f
        .cache
        .enqueue_send(f.y, ClientMessageId::new(), body("y1"), f.me.clone(), 12)
        .await
        .unwrap();
    let mut heads: Vec<i64> = f
        .cache
        .next_outbox(100)
        .unwrap()
        .iter()
        .map(|o| o.local_id)
        .collect();
    heads.sort_unstable();
    assert_eq!(heads, vec![x1, y1]);
    // A head waiting for its retry time blocks its channel only.
    f.cache
        .schedule_retry(x1, 1_000, "timeout".into())
        .await
        .unwrap();
    let heads: Vec<i64> = f
        .cache
        .next_outbox(100)
        .unwrap()
        .iter()
        .map(|o| o.local_id)
        .collect();
    assert_eq!(heads, vec![y1]);
    // A permanently failed head no longer blocks.
    f.cache
        .mark_failed(x1, "invalid_request".into())
        .await
        .unwrap();
    let items = f.cache.next_outbox(100).unwrap();
    assert!(items.iter().any(|o| o.body == "x2"));
    let row = f.cache.open_channel(f.x).unwrap().rows(0..2).unwrap();
    assert!(
        matches!(&row[0].state, DeliveryState::Failed { reason } if reason == "invalid_request")
    );
}

#[tokio::test]
async fn enqueue_is_atomic() {
    let f = fixture().await;
    let local = f
        .cache
        .enqueue_send(
            f.x,
            ClientMessageId::new(),
            MessageBody::parse("a").unwrap(),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    let out = f.cache.next_outbox(1).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].local_id, local);
    // Enqueue into an unknown channel fails and leaves nothing behind.
    let bad = f
        .cache
        .enqueue_send(
            ChannelId::new(),
            ClientMessageId::new(),
            MessageBody::parse("b").unwrap(),
            f.me.clone(),
            1,
        )
        .await;
    assert!(bad.is_err());
    assert_eq!(f.cache.next_outbox(1).unwrap().len(), 1);
}

#[tokio::test]
async fn channel_view_rows_match_order() {
    let f = fixture().await;
    let a = user("a");
    f.cache
        .apply_messages(
            (1..=100)
                .map(|n| msg(f.x, n, &a, &format!("m{n}")))
                .collect(),
        )
        .await
        .unwrap();
    f.cache
        .enqueue_send(
            f.x,
            ClientMessageId::new(),
            MessageBody::parse("p1").unwrap(),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    f.cache
        .enqueue_send(
            f.x,
            ClientMessageId::new(),
            MessageBody::parse("p2").unwrap(),
            f.me.clone(),
            2,
        )
        .await
        .unwrap();
    let mut view = f.cache.open_channel(f.x).unwrap();
    assert_eq!(view.len(), 102);
    let tail = view.rows(100..102).unwrap();
    assert_eq!(
        tail.iter().map(|r| r.body.as_str()).collect::<Vec<_>>(),
        vec!["p1", "p2"]
    );
    let head = view.rows(0..3).unwrap();
    assert_eq!(
        head.iter()
            .map(|r| r.seq.unwrap().get())
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(head[0].author.username, "a");
    // refresh picks up new rows.
    f.cache
        .apply_messages(vec![msg(f.x, 101, &a, "m101")])
        .await
        .unwrap();
    view.refresh().unwrap();
    assert_eq!(view.len(), 103);
    assert_eq!(
        view.rows(100..101).unwrap()[0].body,
        "m101",
        "sent rows sort before pending"
    );
    // out-of-range is clamped, not a panic
    assert_eq!(view.rows(101..500).unwrap().len(), 2);
}

#[tokio::test]
async fn search_finds_cjk_and_emoji_substrings() {
    let f = fixture().await;
    let a = user("a");
    f.cache
        .apply_messages(vec![
            msg(f.x, 1, &a, "今日は良い天気"),
            msg(f.x, 2, &a, "🚀 launch day"),
            msg(f.y, 1, &a, "unrelated"),
        ])
        .await
        .unwrap();
    let hits = f.cache.search("良い天", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].channel_id, f.x);
    assert_eq!(f.cache.search("aun", 10).unwrap().len(), 1);
    assert!(
        f.cache.search("ab", 10).unwrap().is_empty(),
        "under 3 chars returns nothing"
    );
    assert!(
        f.cache.search("\"quoted\" OR x", 10).unwrap().is_empty(),
        "query syntax is not interpreted"
    );
}

/// A hit says who wrote it and when, and `since_ms` leaves out what's older.
#[tokio::test]
async fn a_search_hit_says_who_and_when_and_can_be_kept_recent() {
    let f = fixture().await;
    let a = user("a");
    let page = vec![
        msg(f.x, 1, &a, "launch plan"),
        msg(f.x, 60, &a, "launch day"),
    ];
    let sent_at = page[1].created_at.unix_timestamp() * 1000;
    f.cache.apply_messages(page).await.unwrap();
    let since = |text, since_ms| {
        let query = MessageQuery {
            text,
            since_ms,
            ..Default::default()
        };
        f.cache.search_filtered(&query, 10).unwrap()
    };
    assert_eq!(since("launch", None).len(), 2);
    for text in ["launch", ""] {
        let hits = since(text, Some(sent_at));
        assert_eq!(hits.len(), 1, "{text:?}");
        assert_eq!(hits[0].author, a);
        assert_eq!(hits[0].created_at_ms, sent_at);
    }
}

#[tokio::test]
async fn others_messages_after_a_seq_come_newest_first_without_yours_or_deleted_ones() {
    let f = fixture().await;
    let a = user("a");
    let mut gone = msg(f.x, 5, &a, "");
    gone.deleted = true;
    let batch = vec![
        msg(f.x, 1, &a, "old"),
        msg(f.x, 2, &f.me, "mine"),
        msg(f.x, 3, &a, "new"),
        msg(f.x, 4, &a, "newer"),
        gone,
        msg(f.y, 6, &a, "elsewhere"),
    ];
    f.cache.apply_messages(batch).await.unwrap();
    let bodies = |after, limit| -> Vec<String> {
        (f.cache
            .others_messages_after(f.x, f.me.id, seq(after), limit))
        .unwrap()
        .into_iter()
        .map(|m| m.body)
        .collect()
    };
    assert_eq!(bodies(1, 10), ["newer", "new"]);
    assert_eq!(bodies(1, 1), ["newer"]);
    assert_eq!(bodies(4, 10), Vec::<String>::new());
}

#[tokio::test]
async fn which_of_some_messages_were_deleted_is_one_question() {
    let f = fixture().await;
    let a = user("a");
    let (kept, mut gone, mut other) = (
        msg(f.x, 1, &a, "kept"),
        msg(f.x, 2, &a, ""),
        msg(f.y, 3, &a, ""),
    );
    (gone.deleted, other.deleted) = (true, true);
    let asked = [kept.id, gone.id, MessageId::new()];
    let only = [gone.id].into();
    f.cache
        .apply_messages(vec![kept, gone, other])
        .await
        .unwrap();
    assert_eq!(f.cache.deleted_among(&asked).unwrap(), only);
    assert!(f.cache.deleted_among(&[]).unwrap().is_empty());
}

#[tokio::test]
async fn upsert_removing_channel_purges_its_messages() {
    let f = fixture().await;
    let a = user("a");
    f.cache
        .apply_messages(vec![msg(f.y, 1, &a, "secret")])
        .await
        .unwrap();
    let chan = ChannelDto {
        id: f.x,
        workspace_id: f.ws,
        name: "x".into(),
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
    f.cache
        .upsert_directory(
            vec![WorkspaceDto {
                id: f.ws,
                name: "W".into(),
                role: Role::Member,
                sign_up_allowed: false,
                channels: vec![chan],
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
    assert!(f.cache.open_channel(f.y).unwrap().is_empty());
    assert!(f.cache.search("secret", 10).unwrap().is_empty());
    assert_eq!(
        f.cache.workspaces(f.me.id, "me", |_| false).unwrap()[0]
            .channels
            .len(),
        1
    );
}

/// A mute for a while (`mute.timed.v1`) is shown until its time, and from then on as no
/// mute, without asking the server again.
#[tokio::test]
async fn a_mute_whose_time_has_passed_reads_as_none() {
    let f = fixture().await;
    let now = time::OffsetDateTime::now_utc();
    let chan = |id, name: &str, until| ChannelDto {
        id,
        workspace_id: f.ws,
        name: name.into(),
        kind: ChannelKind::Public,
        medium: Default::default(),
        latest_seq: Seq::ZERO,
        last_read_seq: Seq::ZERO,
        topic: String::new(),
        muted: true,
        muted_until: until,
        slow_mode_s: 0,
        room: None,
        access: Default::default(),
        repository: None,
    };
    let later = now + time::Duration::hours(1);
    let past = now - time::Duration::seconds(1);
    f.cache
        .upsert_directory(
            vec![WorkspaceDto {
                id: f.ws,
                name: "W".into(),
                role: Role::Member,
                sign_up_allowed: false,
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
                welcome_waits: false,
                everyone_moves: false,
                channels: vec![chan(f.x, "x", Some(later)), chan(f.y, "y", Some(past))],
                may_start_rooms: false,
                may_make_events: false,
                everyone_starts_rooms: false,
                everyone_makes_events: false,
                link_cards_off: false,
                youtube_cards_off: false,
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
    let channels = f
        .cache
        .workspaces(f.me.id, "me", |_| false)
        .unwrap()
        .remove(0)
        .channels;
    let (x, y) = (&channels[0], &channels[1]);
    assert!(x.muted);
    assert_eq!(
        x.muted_until.map(|u| u.unix_timestamp()),
        Some(later.unix_timestamp()),
        "kept to the second"
    );
    assert!(!y.muted, "its hour is up");
    assert_eq!(y.muted_until, None);
}

#[test]
fn cache_path_is_per_origin_and_user() {
    let d = std::path::Path::new("/data");
    let (u1, u2) = (UserId::new(), UserId::new());
    let a = Url::parse("https://a.example").unwrap();
    let b = Url::parse("https://b.example").unwrap();
    assert_ne!(cache_path(d, &a, u1), cache_path(d, &b, u1));
    assert_ne!(cache_path(d, &a, u1), cache_path(d, &a, u2));
    assert_eq!(
        cache_path(d, &a, u1),
        cache_path(d, &Url::parse("https://a.example/").unwrap(), u1)
    );
    let p = cache_path(d, &a, u1);
    assert!(!p.to_string_lossy().contains("a.example"));
    assert!(p.to_string_lossy().ends_with(&format!("{u1}.sqlite3")));
}

#[cfg(unix)]
#[test]
fn cache_file_permissions_are_user_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = cache_path(
        dir.path(),
        &Url::parse("https://a.example").unwrap(),
        UserId::new(),
    );
    let _cache = Cache::open(&path).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}

#[tokio::test]
#[ignore = "performance budget; run with --release -- --ignored"]
async fn channel_view_100k_rows_window_under_budget() {
    let f = fixture().await;
    let a = user("a");
    for chunk in (1..=100_000i64).collect::<Vec<_>>().chunks(5_000) {
        f.cache
            .apply_messages(
                chunk
                    .iter()
                    .map(|n| msg(f.x, *n, &a, "a message body of typical length"))
                    .collect(),
            )
            .await
            .unwrap();
    }
    let t = Instant::now();
    let view = f.cache.open_channel(f.x).unwrap();
    let open = t.elapsed();
    let t = Instant::now();
    let rows = view.rows(50_000..50_060).unwrap();
    let window = t.elapsed();
    println!("open_channel(100k) = {open:?}, rows(60) = {window:?}");
    assert_eq!(rows.len(), 60);
    assert!(window.as_millis() < 5, "rows took {window:?}");
    assert!(open.as_millis() < 100, "open took {open:?}");
}

/// Revisiting a channel refreshes its kept view; that must not read every message of a
/// long channel (docs/benchmarks/notes/switch-general.md: it read all 100k rows of
/// `general` on every switch into it).
#[tokio::test]
#[ignore = "performance budget; run with --release -- --ignored"]
async fn channel_view_100k_rows_refresh_under_budget() {
    let f = fixture().await;
    let a = user("a");
    // About the fixture's mean body length, so the rows outgrow SQLite's page cache.
    let body = "a".repeat(250);
    for chunk in (1..=100_000i64).collect::<Vec<_>>().chunks(5_000) {
        f.cache
            .apply_messages(chunk.iter().map(|n| msg(f.x, *n, &a, &body)).collect())
            .await
            .unwrap();
    }
    let mut view = f.cache.open_channel(f.x).unwrap();
    view.refresh().unwrap();
    let mut times: Vec<_> = (0..21)
        .map(|_| {
            let t = Instant::now();
            view.refresh().unwrap();
            t.elapsed()
        })
        .collect();
    times.sort();
    let median = times[times.len() / 2];
    println!("refresh(100k) median = {median:?}");
    assert_eq!(view.len(), 100_000);
    assert!(median.as_micros() < 5_000, "refresh took {median:?}");
}

#[tokio::test]
async fn a_v16_cache_gains_the_live_rows_index() {
    let f = fixture().await;
    let path = f._dir.path().join("c.sqlite3");
    f.cache
        .apply_messages(vec![msg(f.x, 1, &f.me, "kept")])
        .await
        .unwrap();
    let Fx { _dir, cache, x, .. } = f;
    cache.close().await;
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        // Back to the v16 shape: no live-rows index, and no threads (v18, v19).
        c.execute_batch(
            "DROP TABLE forum_posts;
             ALTER TABLE messages DROP COLUMN post_title;
             DROP INDEX messages_live;
             DROP TABLE IF EXISTS thread_follows;
             DROP TABLE thread_drafts;
             DROP TABLE threads;
             DROP INDEX messages_thread_author;
             DROP INDEX messages_thread;
             ALTER TABLE messages DROP COLUMN thread_root;
             ALTER TABLE messages DROP COLUMN thread_seq;
             ALTER TABLE outbox DROP COLUMN thread_root;
             ALTER TABLE outbox DROP COLUMN held_until_ms;
             DROP TABLE reminder_notices;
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
             DROP TABLE inbox_items;
             DROP TABLE inbox_changes;
             ALTER TABLE messages DROP COLUMN thread_read_seq;
             ALTER TABLE messages DROP COLUMN link_cards;
             ALTER TABLE messages DROP COLUMN link_cards_rev;
             ALTER TABLE messages DROP COLUMN event;
             ALTER TABLE messages DROP COLUMN event_rev;
             ALTER TABLE workspaces DROP COLUMN standing;
             DROP TABLE section_channels;
             DROP TABLE channel_sections;
             DROP TABLE channel_opened;
         DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
             PRAGMA user_version = 16;",
        )
        .unwrap();
    }
    let cache = Cache::open(&path).unwrap();
    cache.close().await;
    let c = rusqlite::Connection::open(&path).unwrap();
    let indexed: i64 = c
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'messages_live'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 1);
    let cache = Cache::open(&path).unwrap();
    let view = cache.open_channel(x).unwrap();
    assert_eq!(view.rows(0..view.len()).unwrap()[0].body, "kept");
}

#[tokio::test]
async fn foreign_message_reusing_my_client_message_id_is_not_reconciled() {
    let f = fixture().await;
    let mallory = user("mallory");
    let k = ClientMessageId::new();
    f.cache
        .enqueue_send(f.x, k, MessageBody::parse("mine").unwrap(), f.me.clone(), 1)
        .await
        .unwrap();
    let mut mine = msg(f.x, 1, &f.me, "mine");
    mine.client_message_id = k;
    f.cache.apply_messages(vec![mine.clone()]).await.unwrap();

    // Another member copies my (publicly visible) key; the server allows it because
    // idempotency keys are unique per author.
    let mut forged = msg(f.x, 2, &mallory, "forged");
    forged.client_message_id = k;
    f.cache.apply_messages(vec![forged]).await.unwrap();
    // A pending row must also only reconcile with the same author.
    let k2 = ClientMessageId::new();
    f.cache
        .enqueue_send(
            f.x,
            k2,
            MessageBody::parse("pending").unwrap(),
            f.me.clone(),
            2,
        )
        .await
        .unwrap();
    let mut forged2 = msg(f.x, 3, &mallory, "forged2");
    forged2.client_message_id = k2;
    f.cache.apply_messages(vec![forged2]).await.unwrap();

    let view = f.cache.open_channel(f.x).unwrap();
    let rows = view.rows(0..view.len()).unwrap();
    let got: Vec<_> = rows
        .iter()
        .map(|r| {
            (
                r.seq.map(|s| s.get()),
                r.author.username.as_str(),
                r.body.as_str(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (Some(1), "me", "mine"),
            (Some(2), "mallory", "forged"),
            (Some(3), "mallory", "forged2"),
            (None, "me", "pending")
        ]
    );
    assert_eq!(
        f.cache.resume_map().unwrap()[&f.x],
        seq(3),
        "no hole left behind"
    );
    assert_eq!(
        f.cache.next_outbox(i64::MAX).unwrap().len(),
        1,
        "my pending send is still queued"
    );
}

#[tokio::test]
async fn pre_release_v1_cache_is_rebuilt_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    {
        // Shape of the unreleased v1 schema: client_message_id globally unique.
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "CREATE TABLE messages (local_id INTEGER PRIMARY KEY, client_message_id BLOB UNIQUE, body TEXT);
             INSERT INTO messages VALUES (1, x'00', 'stale');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let cache = Cache::open(&path).unwrap();
    let version: i64 = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 41);
    assert!(
        cache
            .workspaces(UserId::new(), "me", |_| false)
            .unwrap()
            .is_empty()
    );
    assert!(cache.search("stale", 10).unwrap().is_empty());
}

/// What a newer YAPP left of a cache at `path`: `change` made to it, and nothing tidied up on
/// closing, as after a crash.
fn left_by_a_newer_build(path: &std::path::Path, change: &str) {
    use rusqlite::config::DbConfig;
    let newer = rusqlite::Connection::open(path).unwrap();
    newer
        .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .unwrap();
    newer.execute_batch(change).unwrap();
}

/// Everything in the file at `path` and in the log beside it.
fn bytes_of(path: &std::path::Path) -> [Option<Vec<u8>>; 2] {
    let log = path.with_extension("sqlite3-wal");
    [path, &log].map(|file| std::fs::read(file).ok())
}

#[tokio::test]
async fn a_cache_from_a_newer_build_is_refused_and_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    // That it's newer may be in the file, or only in the log beside it.
    let not_tidied = "CREATE TABLE new (what TEXT); INSERT INTO new VALUES ('kept'); \
                      PRAGMA user_version = 99;";
    let another_way = format!("PRAGMA journal_mode = DELETE; {not_tidied}");
    for (name, change) in [("log", not_tidied), ("file", &another_way)] {
        let path = dir.path().join(format!("{name}.sqlite3"));
        Cache::open(&path).unwrap().close().await;
        left_by_a_newer_build(&path, change);
        let before = bytes_of(&path);
        assert_eq!(before[1].is_some(), name == "log");
        for _ in 0..2 {
            let refused = Cache::open(&path).err();
            assert!(
                matches!(
                    refused,
                    Some(ClientError::IncompatibleCache { version: 99 })
                ),
                "{name}: {refused:?}"
            );
            assert!(bytes_of(&path) == before, "{name}: written to");
        }
        let newer = rusqlite::Connection::open(&path).unwrap();
        let kept: String = newer
            .query_row("SELECT what FROM new", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "kept");
    }
}

/// Only a higher version is a newer YAPP's: no newer one helps with the rest.
#[tokio::test]
async fn a_damaged_cache_isnt_taken_for_a_newer_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    Cache::open(&path).unwrap().close().await;
    left_by_a_newer_build(&path, "PRAGMA user_version = -3;");
    let refused = Cache::open(&path).err();
    assert!(
        matches!(refused, Some(ClientError::Corrupt(_))),
        "{refused:?}"
    );
    std::fs::write(&path, "no database at all, but some words").unwrap();
    let _ = std::fs::remove_file(path.with_extension("sqlite3-wal"));
    let refused = Cache::open(&path).err();
    assert!(matches!(refused, Some(ClientError::Db(_))), "{refused:?}");
}

#[tokio::test]
async fn message_by_client_id_tracks_delivery_for_its_author_only() {
    let f = fixture().await;
    let k = ClientMessageId::new();
    assert!(f.cache.message_by_client_id(f.me.id, k).unwrap().is_none());
    f.cache
        .enqueue_send(f.x, k, MessageBody::parse("hi").unwrap(), f.me.clone(), 1)
        .await
        .unwrap();
    let row = f.cache.message_by_client_id(f.me.id, k).unwrap().unwrap();
    assert_eq!((row.state, row.seq), (DeliveryState::Pending, None));
    let at = f.cache.message_at(row.local_id).unwrap().unwrap();
    assert_eq!((at.body.as_str(), at.id), ("hi", None));
    assert!(f.cache.message_at(row.local_id + 1).unwrap().is_none());
    let mut m = msg(f.x, 7, &f.me, "hi");
    m.client_message_id = k;
    f.cache.apply_messages(vec![m]).await.unwrap();
    let row = f.cache.message_by_client_id(f.me.id, k).unwrap().unwrap();
    assert_eq!((row.state, row.seq), (DeliveryState::Sent, Some(seq(7))));
    assert!(
        f.cache
            .message_by_client_id(user("other").id, k)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn position_of_finds_sent_and_pending_rows_of_this_channel_only() {
    let f = fixture().await;
    let a = user("a");
    f.cache
        .apply_messages(
            (1..=50)
                .map(|n| msg(f.x, n, &a, &format!("m{n}")))
                .chain([msg(f.y, 1, &a, "elsewhere")])
                .collect(),
        )
        .await
        .unwrap();
    f.cache
        .enqueue_send(
            f.x,
            ClientMessageId::new(),
            MessageBody::parse("p1").unwrap(),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    let view = f.cache.open_channel(f.x).unwrap();
    for ix in [0usize, 17, 49, 50] {
        let row = &view.rows(ix..ix + 1).unwrap()[0];
        assert_eq!(
            view.position_of(row.local_id).unwrap(),
            Some(ix),
            "row {ix}"
        );
    }
    let other = f.cache.open_channel(f.y).unwrap();
    let foreign = other.rows(0..1).unwrap()[0].local_id;
    assert_eq!(
        view.position_of(foreign).unwrap(),
        None,
        "row of another channel"
    );
    assert_eq!(view.position_of(i64::MAX).unwrap(), None, "unknown row");
}

#[tokio::test]
async fn a_v2_cache_upgrades_to_the_latest_keeping_unsent_messages() {
    let f = fixture().await;
    let path = f._dir.path().join("c.sqlite3");
    f.cache
        .enqueue_send(
            f.x,
            ClientMessageId::new(),
            MessageBody::parse("unsent").unwrap(),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    let Fx { _dir, cache, x, .. } = f;
    cache.close().await;
    {
        // Back to the v2 shape: every channel in a workspace, no direct_members.
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE forum_posts;
             ALTER TABLE messages DROP COLUMN post_title;
             CREATE TABLE channels_v2 (
                 id BLOB PRIMARY KEY,
                 workspace_id BLOB NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
                 name TEXT NOT NULL, kind TEXT NOT NULL, position INTEGER NOT NULL,
                 latest_seq INTEGER NOT NULL DEFAULT 0, base_seq INTEGER NOT NULL DEFAULT 0,
                 contiguous_seq INTEGER NOT NULL DEFAULT 0);
             INSERT INTO channels_v2 SELECT id, workspace_id, name, kind, position,
                 latest_seq, base_seq, contiguous_seq FROM channels;
             DROP TABLE channels;
             ALTER TABLE channels_v2 RENAME TO channels;
             DROP TABLE direct_members;
             DROP INDEX messages_author;
             DROP INDEX messages_live;
             DROP TABLE IF EXISTS thread_follows;
             DROP TABLE thread_drafts;
             DROP TABLE threads;
             DROP INDEX messages_thread_author;
             DROP INDEX messages_thread;
             ALTER TABLE messages DROP COLUMN thread_root;
             ALTER TABLE messages DROP COLUMN thread_seq;
             ALTER TABLE outbox DROP COLUMN thread_root;
             ALTER TABLE outbox DROP COLUMN held_until_ms;
             DROP TABLE reminder_notices;
             ALTER TABLE messages DROP COLUMN forwarded;
             ALTER TABLE messages DROP COLUMN attachments;
             ALTER TABLE messages DROP COLUMN reactions;
             ALTER TABLE messages DROP COLUMN reactions_rev;
             ALTER TABLE messages DROP COLUMN reply_to;
             ALTER TABLE messages DROP COLUMN reply_to_seq;
             ALTER TABLE messages DROP COLUMN gif;
             ALTER TABLE messages DROP COLUMN call;
             ALTER TABLE messages DROP COLUMN components;
             ALTER TABLE messages DROP COLUMN poll;
             ALTER TABLE messages DROP COLUMN poll_rev;
             ALTER TABLE messages DROP COLUMN silent;
             ALTER TABLE messages DROP COLUMN also_in_channel;
             DROP TABLE prefs;
             DROP TABLE friends;
             DROP TABLE voice_played;
             DROP TABLE inbox_items;
             DROP TABLE inbox_changes;
             ALTER TABLE messages DROP COLUMN thread_read_seq;
             ALTER TABLE messages DROP COLUMN link_cards;
             ALTER TABLE messages DROP COLUMN link_cards_rev;
             ALTER TABLE messages DROP COLUMN event;
             ALTER TABLE messages DROP COLUMN event_rev;
             ALTER TABLE workspaces DROP COLUMN standing;
             ALTER TABLE users DROP COLUMN bot;
             ALTER TABLE users DROP COLUMN avatar_id;
             ALTER TABLE messages DROP COLUMN edited_at_ms;
             ALTER TABLE messages DROP COLUMN deleted;
             ALTER TABLE messages DROP COLUMN rev;
             DROP TABLE section_channels;
             DROP TABLE channel_sections;
             DROP TABLE channel_opened;
         DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
             PRAGMA user_version = 2;",
        )
        .unwrap();
    }
    let cache = Cache::open(&path).unwrap();
    assert_eq!(
        cache.next_outbox(i64::MAX).unwrap().len(),
        1,
        "still queued"
    );
    let view = cache.open_channel(x).unwrap();
    assert_eq!(view.rows(0..view.len()).unwrap()[0].body, "unsent");
    assert!(cache.directs(UserId::new(), |_| false).unwrap().is_empty());
}

#[tokio::test]
async fn the_newest_revision_wins_whatever_order_updates_arrive_in() {
    let f = fixture().await;
    let original = msg(f.x, 1, &f.me, "v0");
    f.cache
        .apply_messages(vec![original.clone()])
        .await
        .unwrap();
    let state = |body: &str, rev: u64, deleted: bool| {
        let mut m = original.clone();
        m.body = body.into();
        m.rev = rev;
        m.deleted = deleted;
        m.edited_at = Some(datetime!(2026-12-13 11:00:00 UTC));
        m
    };
    let shown = |cache: &Cache| {
        let v = cache.open_channel(f.x).unwrap();
        v.rows(0..v.len())
            .unwrap()
            .into_iter()
            .map(|r| (r.body, r.edited))
            .collect::<Vec<_>>()
    };
    let d = f
        .cache
        .apply_messages(vec![state("v2", 2, false)])
        .await
        .unwrap();
    assert_eq!(d.channels, vec![f.x], "an edit counts as a change");
    f.cache
        .apply_messages(vec![state("v1", 1, false)])
        .await
        .unwrap();
    assert_eq!(
        shown(&f.cache),
        [("v2".to_string(), true)],
        "an older edit arriving late is ignored"
    );

    f.cache
        .apply_messages(vec![state("", 3, true)])
        .await
        .unwrap();
    assert!(shown(&f.cache).is_empty(), "deleted messages aren't shown");
    assert!(f.cache.search("v2", 10).unwrap().is_empty());
    assert_eq!(
        f.cache.resume_map().unwrap()[&f.x],
        seq(1),
        "the seq stays held: no hole"
    );

    f.cache.set_revision(f.x, 3).await.unwrap();
    f.cache.set_revision(f.x, 2).await.unwrap();
    assert_eq!(
        f.cache.revisions().unwrap()[&f.x],
        3,
        "the cursor never goes back"
    );
}

#[tokio::test]
async fn an_older_reaction_frame_cant_undo_a_newer_one_and_edits_keep_reactions() {
    let f = fixture().await;
    let m = msg(f.x, 1, &f.me, "pizza?");
    f.cache.apply_messages(vec![m.clone()]).await.unwrap();
    let pizza = ReactionEmoji::parse("🍕").unwrap();
    let change = |rev, count, added| ReactionChange {
        channel_id: f.x,
        message_id: m.id,
        rev,
        reactions: (count > 0)
            .then(|| ReactionDto {
                emoji: pizza.clone(),
                count,
                me: false,
            })
            .into_iter()
            .collect(),
        user_id: f.me.id,
        emoji: pizza.clone(),
        added,
    };
    let shown = |cache: &Cache| {
        let v = cache.open_channel(f.x).unwrap();
        v.rows(0..1).unwrap()[0]
            .reactions
            .iter()
            .map(|r| (r.count, r.me))
            .collect::<Vec<_>>()
    };
    assert!(
        f.cache
            .apply_reaction_change(change(2, 2, true), f.me.id)
            .await
            .unwrap()
    );
    assert_eq!(shown(&f.cache), vec![(2, true)], "mine: I made the change");
    assert!(
        !f.cache
            .apply_reaction_change(change(1, 0, false), f.me.id)
            .await
            .unwrap(),
        "late and older: ignored"
    );
    assert_eq!(shown(&f.cache), vec![(2, true)]);

    let edited = MessageDto {
        components: Vec::new(),
        body: "pizza!".into(),
        rev: 3,
        edited_at: Some(datetime!(2026-12-14 05:00:00 UTC)),
        reactions: None,
        ..m.clone()
    };
    f.cache.apply_messages(vec![edited]).await.unwrap();
    assert_eq!(
        shown(&f.cache),
        vec![(2, true)],
        "an edit that doesn't say keeps them"
    );
}

/// Reactions and text are versioned apart: frames for one can arrive late without
/// shadowing the other (review of M1.5 slice 1).
#[tokio::test]
async fn reactions_and_edits_arriving_out_of_order_both_land() {
    let f = fixture().await;
    let m = msg(f.x, 1, &f.me, "tonihgt");
    f.cache.apply_messages(vec![m.clone()]).await.unwrap();
    let eyes = ReactionEmoji::parse("👀").unwrap();
    let change = |rev| ReactionChange {
        channel_id: f.x,
        message_id: m.id,
        rev,
        reactions: vec![ReactionDto {
            emoji: eyes.clone(),
            count: 1,
            me: false,
        }],
        user_id: UserId::new(),
        emoji: eyes.clone(),
        added: true,
    };
    let edit = |rev, body: &str| MessageDto {
        components: Vec::new(),
        body: body.into(),
        rev,
        edited_at: Some(datetime!(2026-12-14 05:00:00 UTC)),
        reactions: None,
        ..m.clone()
    };
    let shown = |cache: &Cache| {
        let v = cache.open_channel(f.x).unwrap();
        let row = v.rows(0..1).unwrap().remove(0);
        (row.body, row.reactions.len())
    };
    // Reaction at rev 6 published before the edit at rev 5.
    f.cache
        .apply_reaction_change(change(6), f.me.id)
        .await
        .unwrap();
    f.cache
        .apply_messages(vec![edit(5, "tonight")])
        .await
        .unwrap();
    assert_eq!(
        shown(&f.cache),
        ("tonight".to_string(), 1),
        "the late edit lands"
    );

    // Edit at rev 8 before a reaction at rev 7.
    f.cache
        .apply_messages(vec![edit(8, "tonight!")])
        .await
        .unwrap();
    let removed = ReactionChange {
        reactions: Vec::new(),
        added: false,
        ..change(7)
    };
    f.cache
        .apply_reaction_change(removed, f.me.id)
        .await
        .unwrap();
    assert_eq!(
        shown(&f.cache),
        ("tonight!".to_string(), 0),
        "the late reaction lands"
    );
}

#[tokio::test]
async fn a_newer_copy_with_no_reactions_clears_held_ones() {
    let f = fixture().await;
    let m = msg(f.x, 1, &f.me, "hi");
    let wave = ReactionDto {
        emoji: ReactionEmoji::parse("👋").unwrap(),
        count: 1,
        me: false,
    };
    let held = MessageDto {
        components: Vec::new(),
        rev: 2,
        reactions: Some(vec![wave]),
        ..m.clone()
    };
    f.cache.apply_messages(vec![held]).await.unwrap();
    let newer = MessageDto {
        components: Vec::new(),
        rev: 3,
        reactions: Some(Vec::new()),
        ..m.clone()
    };
    f.cache.apply_messages(vec![newer]).await.unwrap();
    let v = f.cache.open_channel(f.x).unwrap();
    assert!(v.rows(0..1).unwrap()[0].reactions.is_empty());
}

/// A bot may change its card often: the row stays where it is, showing the new card, and
/// what's unread stays as it was.
#[tokio::test]
async fn a_changed_card_stays_in_place_and_marks_nothing_unread() {
    let f = fixture().await;
    let bot = UserDto {
        bot: true,
        ..user("whos-in")
    };
    let card = |value| {
        let content = vec![WidgetNode::Progress {
            label: None,
            value,
            max: 5,
        }];
        vec![ComponentDto::Card(CardDto { content })]
    };
    let posted = MessageDto {
        components: card(1),
        ..msg(f.x, 1, &bot, "Who's in?")
    };
    let after = msg(f.x, 2, &user("a"), "me!");
    f.cache
        .apply_messages(vec![posted.clone(), after])
        .await
        .unwrap();
    let unread = f.cache.unread(f.x, f.me.id).unwrap();
    for n in 2..=4 {
        let changed = MessageDto {
            components: card(n),
            rev: u64::from(n),
            edited_at: Some(datetime!(2026-12-14 05:00:00 UTC)),
            ..posted.clone()
        };
        f.cache.apply_messages(vec![changed]).await.unwrap();
    }
    assert_eq!(f.cache.unread(f.x, f.me.id).unwrap(), unread);
    let rows = f.cache.open_channel(f.x).unwrap().rows(0..2).unwrap();
    assert_eq!(rows[0].body, "Who's in?");
    assert_eq!(rows[0].components, card(4));
    assert_eq!(rows[1].body, "me!");
}

/// An app from before v33 kept a component it didn't know as just "unknown". Once
/// updated it fetches those channels again, and only those.
#[tokio::test]
async fn a_channel_whose_components_were_lost_is_fetched_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    let f = fixture_in(dir).await;
    let bot = user("whos-in");
    for channel in [f.x, f.y] {
        let batch = vec![msg(channel, 1, &bot, "one"), msg(channel, 2, &bot, "two")];
        f.cache.apply_messages(batch).await.unwrap();
    }
    let body = MessageBody::parse("not sent yet").unwrap();
    f.cache
        .enqueue_send(f.x, ClientMessageId::new(), body, f.me.clone(), 5)
        .await
        .unwrap();
    let Fx {
        _dir, cache, x, y, ..
    } = f;
    cache.close().await;
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute(
            "UPDATE messages SET components = '[{\"type\":\"unknown\"}]'
             WHERE channel_id = ?1 AND seq = 1",
            [x.as_uuid().as_bytes().to_vec()],
        )
        .unwrap();
        // Someone writing about it is not it.
        c.execute(
            "UPDATE messages SET components = ?2 WHERE channel_id = ?1 AND seq = 1",
            rusqlite::params![
                y.as_uuid().as_bytes().to_vec(),
                r#"[{"type":"note","text":"\"type\":\"unknown\""}]"#
            ],
        )
        .unwrap();
        c.execute_batch(
            "ALTER TABLE messages DROP COLUMN link_cards;
             ALTER TABLE messages DROP COLUMN link_cards_rev;
             DROP TABLE section_channels;
             DROP TABLE channel_sections;
             DROP TABLE channel_opened;
         DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
             DROP TABLE voice_played;
             ALTER TABLE messages DROP COLUMN event;
             ALTER TABLE messages DROP COLUMN event_rev;
             ALTER TABLE workspaces DROP COLUMN standing;
             PRAGMA user_version = 32;",
        )
        .unwrap();
    }
    let cache = Cache::open(&path).unwrap();
    let bodies = |channel| {
        let view = cache.open_channel(channel).unwrap();
        let rows = view.rows(0..view.len()).unwrap();
        rows.into_iter().map(|r| r.body).collect::<Vec<_>>()
    };
    assert_eq!(bodies(x), ["not sent yet"], "what you wrote stays");
    assert_eq!(cache.resume_map().unwrap()[&x], Seq::ZERO, "fetched anew");
    assert_eq!(bodies(y), ["one", "two"], "the others stay as they are");
    assert_eq!(cache.resume_map().unwrap()[&y], seq(2));
}

#[tokio::test]
async fn device_preferences_are_kept_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    {
        let cache = Cache::open(&path).unwrap();
        assert_eq!(cache.pref("emoji.recent").unwrap(), None);
        cache.set_pref("emoji.recent", "[\"👍\"]").await.unwrap();
        cache
            .set_pref("emoji.recent", "[\"🎉\",\"👍\"]")
            .await
            .unwrap();
        cache.close().await;
    }
    let cache = Cache::open(&path).unwrap();
    assert_eq!(
        cache.pref("emoji.recent").unwrap().as_deref(),
        Some("[\"🎉\",\"👍\"]")
    );
}

#[tokio::test]
async fn a_draft_is_kept_per_channel_until_cleared_or_the_channel_goes() {
    let f = fixture().await;
    f.cache
        .save_draft(Timeline::Channel(f.x), "half a thought")
        .await
        .unwrap();
    assert_eq!(
        f.cache.draft(Timeline::Channel(f.x)).unwrap(),
        "half a thought"
    );
    assert_eq!(
        f.cache.draft(Timeline::Channel(f.y)).unwrap(),
        "",
        "per channel"
    );
    f.cache
        .save_draft(Timeline::Channel(f.x), "")
        .await
        .unwrap();
    assert_eq!(
        f.cache.draft(Timeline::Channel(f.x)).unwrap(),
        "",
        "cleared"
    );

    f.cache
        .save_draft(Timeline::Channel(f.y), "about y")
        .await
        .unwrap();
    let only_x = ChannelDto {
        id: f.x,
        workspace_id: f.ws,
        name: "x".into(),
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
    let ws = WorkspaceDto {
        id: f.ws,
        name: "W".into(),
        role: Role::Member,
        sign_up_allowed: false,
        channels: vec![only_x],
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
        tone: Default::default(),
        soundboard: false,
        standing: None,
        sections: Vec::new(),
        look: Default::default(),
    };
    f.cache.upsert_directory(vec![ws], vec![]).await.unwrap();
    assert_eq!(
        f.cache.draft(Timeline::Channel(f.y)).unwrap(),
        "",
        "y is gone, and its draft"
    );
}

#[tokio::test]
async fn mentions_sent_in_the_same_millisecond_keep_the_order_they_were_sent() {
    let f = fixture().await;
    let a = user("a");
    let at = datetime!(2026-12-13 10:00:00 UTC);
    let mut first = msg(f.x, 1, &a, "hey @me");
    let mut second = msg(f.y, 1, &a, "@me, look");
    (first.created_at, second.created_at) = (at, at);
    // The server's ids follow the order it took the messages in; this cache hears of
    // the later one first (another channel's sync came in sooner).
    f.cache.apply_messages(vec![second]).await.unwrap();
    f.cache.apply_messages(vec![first]).await.unwrap();

    let newest_first: Vec<_> = f
        .cache
        .mentions(f.me.id, "me", 10, |_| false)
        .unwrap()
        .into_iter()
        .map(|m| m.message.body)
        .collect();
    assert_eq!(newest_first, ["@me, look", "hey @me"]);
}

/// Polls (#161) are versioned apart from the text; a shared copy keeps your picks; a
/// late, older change is ignored; a deleted message's poll goes.
#[tokio::test]
async fn a_poll_keeps_your_picks_and_its_newest_counts() {
    use yapp_domain::{PollChoice, PollOptionId};
    use yapp_protocol::polls::{PollChange, PollDto, PollOptionDto, VoteDto};
    let f = fixture().await;
    let (pizza, sushi) = (PollOptionId::new(), PollOptionId::new());
    let poll = |votes: [u32; 2], mine: Option<Vec<PollOptionId>>| PollDto {
        options: [pizza, sushi]
            .iter()
            .zip(votes)
            .map(|(id, votes)| PollOptionDto {
                id: *id,
                text: "o".into(),
                votes,
            })
            .collect(),
        choice: PollChoice::One,
        ends_at: None,
        closed: false,
        voters: votes.iter().sum(),
        mine,
    };
    let m = MessageDto {
        poll: Some(poll([0, 0], None)),
        event: None,
        ..msg(f.x, 1, &f.me, "Lunch?")
    };
    f.cache.apply_messages(vec![m.clone()]).await.unwrap();
    let shown = |cache: &Cache| {
        let v = cache.open_channel(f.x).unwrap();
        let p = v.rows(0..1).unwrap()[0].poll.clone().unwrap();
        (
            p.options.iter().map(|o| o.votes).collect::<Vec<_>>(),
            p.mine,
        )
    };
    assert_eq!(
        shown(&f.cache),
        (vec![0, 0], Some(vec![])),
        "none of yours yet"
    );

    let change = |rev, votes, vote: Option<VoteDto>| PollChange {
        channel_id: f.x,
        message_id: m.id,
        rev,
        poll: poll(votes, None),
        vote,
    };
    let mine = VoteDto {
        user_id: f.me.id,
        choices: vec![sushi],
    };
    let changed = f
        .cache
        .apply_poll_change(change(3, [0, 1], Some(mine)), f.me.id);
    assert!(changed.await.unwrap().is_some());
    assert_eq!(shown(&f.cache), (vec![0, 1], Some(vec![sushi])));
    let theirs = VoteDto {
        user_id: UserId::new(),
        choices: vec![pizza],
    };
    f.cache
        .apply_poll_change(change(4, [1, 1], Some(theirs.clone())), f.me.id)
        .await
        .unwrap();
    assert_eq!(
        shown(&f.cache),
        (vec![1, 1], Some(vec![sushi])),
        "still yours"
    );
    let late = f
        .cache
        .apply_poll_change(change(2, [9, 9], Some(theirs)), f.me.id);
    assert!(late.await.unwrap().is_none(), "late and older: ignored");

    // An edit of the text at rev 5, shared (no picks): the picks stay.
    let edited = MessageDto {
        body: "Lunch at 1?".into(),
        rev: 5,
        poll: Some(poll([1, 1], None)),
        event: None,
        ..m.clone()
    };
    f.cache.apply_messages(vec![edited]).await.unwrap();
    assert_eq!(shown(&f.cache), (vec![1, 1], Some(vec![sushi])));

    let deleted = MessageDto {
        body: String::new(),
        deleted: true,
        rev: 6,
        poll: None,
        event: None,
        ..m
    };
    f.cache.apply_messages(vec![deleted]).await.unwrap();
    let v = f.cache.open_channel(f.x).unwrap();
    assert!(v.is_empty() || v.rows(0..1).unwrap()[0].poll.is_none());
}

/// What logout deletes if it can't remove the files: nothing of the account's friends is
/// left in them.
#[tokio::test]
async fn deleting_everything_forgets_friends_too() {
    let f = fixture().await;
    let lists = yapp_protocol::friends::FriendsResponse {
        friends: vec![yapp_protocol::friends::FriendDto {
            user: f.me.clone(),
            since: datetime!(2026-12-21 12:00:00 UTC),
        }],
        incoming: Vec::new(),
        outgoing: Vec::new(),
    };
    f.cache.store_friends(Some(&lists)).await.unwrap();
    assert_eq!(f.cache.friends().unwrap(), Some(lists));
    Cache::empty(&f._dir.path().join("c.sqlite3")).unwrap();
    assert_eq!(f.cache.friends().unwrap(), None);
}

/// Link cards are versioned apart from the text, and a copy that says nothing of them
/// (a frame from before any were looked up) keeps the ones held.
#[tokio::test]
async fn older_news_of_a_link_card_never_replaces_newer() {
    let f = fixture().await;
    let mut message = msg(f.x, 1, &user("a"), "https://github.com/acme/app/pull/412");
    let card = |title: &str, as_of| LinkCardDto {
        url: "https://github.com/acme/app/pull/412".into(),
        kind: LinkCardKind::PullRequest,
        repo: "acme/app".into(),
        number: 412,
        title: title.into(),
        state: LinkCardState::Open,
        assignees: Vec::new(),
        workflow: None,
        branch: None,
        name: None,
        author: None,
        lines: None,
        picture: None,
        as_of,
    };
    let (at, later) = (
        datetime!(2026-12-22 14:05 UTC),
        datetime!(2026-12-22 15:05 UTC),
    );
    let news = async |rev, cards: Vec<LinkCardDto>| {
        let change = LinkCardsChange {
            channel_id: f.x,
            message_id: message.id,
            rev,
            cards,
        };
        f.cache.apply_link_cards(change).await.unwrap()
    };
    let shown = || {
        let view = f.cache.open_channel(f.x).unwrap();
        view.rows(0..view.len())
            .unwrap()
            .into_iter()
            .flat_map(|m| m.link_cards)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        news(1, vec![card("Early", at)]).await,
        AppliedDelta::default(),
        "of a message not held"
    );
    f.cache.apply_messages(vec![message.clone()]).await.unwrap();
    assert_eq!(shown(), []);
    assert_eq!(news(3, vec![card("New", at)]).await.channels, [f.x]);
    assert_eq!(shown(), [card("New", at)]);
    assert_eq!(news(2, vec![]).await, AppliedDelta::default(), "late news");
    message.rev = 4;
    f.cache.apply_messages(vec![message.clone()]).await.unwrap();
    assert_eq!(shown(), [card("New", at)], "it doesn't say");
    // The same revision again, looked at later.
    news(3, vec![card("New", later)]).await;
    assert_eq!(shown(), [card("New", later)]);
    // History says there are none any more.
    let bare = MessageDto {
        rev: 5,
        link_cards: Some(vec![]),
        ..message.clone()
    };
    f.cache.apply_messages(vec![bare]).await.unwrap();
    assert_eq!(shown(), []);
    // Late news of a card doesn't bring it back; a deleted message has none at all.
    news(4, vec![card("New", later)]).await;
    assert_eq!(shown(), []);
    news(6, vec![card("Back", later)]).await;
    let gone = MessageDto {
        rev: 7,
        deleted: true,
        body: String::new(),
        ..message.clone()
    };
    f.cache.apply_messages(vec![gone]).await.unwrap();
    assert_eq!(shown(), []);
}

/// Takes a cache back to v34.
const BEFORE_VOICE_PLAYED: &str = "
    ALTER TABLE messages DROP COLUMN event;
    ALTER TABLE messages DROP COLUMN event_rev;
    ALTER TABLE workspaces DROP COLUMN standing;
    DROP TABLE section_channels;
    DROP TABLE channel_sections;
    DROP TABLE channel_opened;
         DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
    DROP TABLE voice_played;
    PRAGMA user_version = 34;";

/// An app from before v35 kept a voice message as a plain file. Once updated it fetches
/// those channels again, and only those.
#[tokio::test]
async fn a_channel_with_voice_messages_kept_as_plain_files_is_fetched_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    let f = fixture_in(dir).await;
    let kim = user("kim");
    let file = |name: &str, voice| AttachmentDto {
        id: AttachmentId::new(),
        name: name.into(),
        size: 9_000,
        content_type: "application/octet-stream".into(),
        image: None,
        sticker: false,
        voice,
        video: None,
    };
    let known = VoiceDto {
        duration_ms: 2_000,
        waveform: Waveform::FLAT,
    };
    for (channel, file) in [
        (f.x, file(FILE_NAME, None)),
        (f.y, file(FILE_NAME, Some(known))),
    ] {
        let mut first = msg(channel, 1, &kim, "listen");
        first.attachments = vec![file];
        // Someone writing about one is not one.
        let batch = vec![first, msg(channel, 2, &kim, FILE_NAME)];
        f.cache.apply_messages(batch).await.unwrap();
    }
    let Fx {
        _dir, cache, x, y, ..
    } = f;
    cache.close().await;
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(BEFORE_VOICE_PLAYED)
        .unwrap();
    let cache = Cache::open(&path).unwrap();
    assert_eq!(cache.open_channel(x).unwrap().len(), 0);
    assert_eq!(cache.resume_map().unwrap()[&x], Seq::ZERO, "fetched anew");
    assert_eq!(cache.open_channel(y).unwrap().len(), 2);
    assert_eq!(cache.resume_map().unwrap()[&y], seq(2));
    assert!(cache.voice_played().unwrap().is_empty());
}

/// Rows whose files can't be read don't keep the app from starting, nor the others from
/// being looked at.
#[tokio::test]
async fn unreadable_files_do_not_stop_the_update_for_voice_messages() {
    for unreadable in ["", "[{", "7", "[7, \"x\", null]", "[\"{\"]"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        let f = fixture_in(dir).await;
        let kim = user("kim");
        for channel in [f.x, f.y] {
            let batch = vec![msg(channel, 1, &kim, "one"), msg(channel, 2, &kim, "two")];
            f.cache.apply_messages(batch).await.unwrap();
        }
        let Fx {
            _dir, cache, x, y, ..
        } = f;
        cache.close().await;
        let conn = rusqlite::Connection::open(&path).unwrap();
        let set = "UPDATE messages SET attachments = ?1 WHERE seq = ?2 AND channel_id = ?3";
        let plain = r#"[{"name": "Voice message.ogg"}]"#;
        for channel in [x, y] {
            let id = channel.as_uuid().as_bytes().to_vec();
            assert_eq!(conn.execute(set, (unreadable, 1, &id)).unwrap(), 1);
        }
        let id = y.as_uuid().as_bytes().to_vec();
        assert_eq!(conn.execute(set, (plain, 2, &id)).unwrap(), 1);
        conn.execute_batch(BEFORE_VOICE_PLAYED).unwrap();
        drop(conn);
        let cache = Cache::open(&path).unwrap_or_else(|e| panic!("{unreadable}: {e}"));
        assert_eq!(cache.resume_map().unwrap()[&x], seq(2), "{unreadable}");
        assert_eq!(cache.resume_map().unwrap()[&y], Seq::ZERO, "{unreadable}");
    }
}

/// Where you stand is there before the first connection, custom roles included, and a
/// cache from before them goes by your built-in role until the next list.
#[tokio::test]
async fn where_you_stand_is_kept_and_an_older_cache_goes_by_the_role() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    let mut list = vec![WorkspaceDto {
        id: WorkspaceId::new(),
        name: "W".into(),
        role: Role::Moderator,
        sign_up_allowed: false,
        channels: Vec::new(),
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
        sections: Vec::new(),
        kept_out: Vec::new(),
        tone: Default::default(),
        soundboard: false,
        standing: Some(StandingDto {
            level: Level::Staff,
            switches: vec![Switch::InvitePeople],
            roles: Vec::new(),
        }),
        look: Default::default(),
    }];
    let open = || Cache::open(&path).unwrap();
    let kept =
        |cache: &Cache| cache.workspaces(UserId::new(), "me", |_| false).unwrap()[0].standing;
    let cache = open();
    cache.upsert_directory(list.clone(), vec![]).await.unwrap();
    cache.close().await;
    let cache = open();
    let me = kept(&cache);
    assert_eq!((me.role(), me.level()), (Role::Moderator, Level::Staff));
    assert!(me.may(Power::ManageInvites) && !me.may(Power::TimeOut));
    cache.close().await;

    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch(
        "ALTER TABLE messages DROP COLUMN event;
         ALTER TABLE messages DROP COLUMN event_rev;
         ALTER TABLE workspaces DROP COLUMN standing;
         DROP TABLE section_channels; DROP TABLE channel_sections; DROP TABLE channel_opened;
         DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
         PRAGMA user_version = 35;",
    )
    .unwrap();
    drop(c);
    let cache = open();
    assert_eq!(kept(&cache), Standing::before_roles(Role::Moderator));
    cache.close().await;

    // A row that can't be read keeps nobody from their messages: neither while the cache
    // is brought up to date nor after.
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch(
        "ALTER TABLE messages DROP COLUMN event;
         ALTER TABLE messages DROP COLUMN event_rev;
         ALTER TABLE workspaces DROP COLUMN standing;
         UPDATE workspaces SET role = 'emperor';
         DROP TABLE section_channels; DROP TABLE channel_sections; DROP TABLE channel_opened;
         DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
         PRAGMA user_version = 35;",
    )
    .unwrap();
    drop(c);
    assert_eq!(kept(&open()), Standing::before_roles(Role::Member));
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch("UPDATE workspaces SET standing = '{\"level\"', role = 'moderator';")
        .unwrap();
    drop(c);
    let cache = open();
    assert_eq!(kept(&cache), Standing::before_roles(Role::Moderator));

    // A server that went back to before roles says nothing of them: what it said before
    // doesn't linger.
    cache.upsert_directory(list.clone(), vec![]).await.unwrap();
    list[0].standing = None;
    cache.upsert_directory(list, vec![]).await.unwrap();
    assert_eq!(kept(&cache), Standing::before_roles(Role::Moderator));
}

/// The server lists conversations by when they were begun; who talked last is known here.
#[tokio::test]
async fn conversations_are_known_by_who_talked_last() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
    let ann = user("ann");
    let [quiet, silent, loud] = [ChannelId::new(), ChannelId::new(), ChannelId::new()];
    let direct = |id| {
        serde_json::from_value(serde_json::json!({
            "id": id, "members": [ann], "latest_seq": 0,
        }))
        .unwrap()
    };
    let directs = vec![direct(quiet), direct(silent), direct(loud)];
    cache.upsert_directory(Vec::new(), directs).await.unwrap();
    let mut early = msg(quiet, 1, &ann, "hello");
    let late = msg(loud, 1, &ann, "hello");
    early.created_at = late.created_at - time::Duration::hours(1);
    cache.apply_messages(vec![late, early]).await.unwrap();
    assert_eq!(cache.directs_lately().unwrap(), [loud, quiet, silent]);
}

#[tokio::test]
async fn what_youtube_said_is_neither_shown_nor_kept_past_its_30_days() {
    let f = fixture().await;
    let now = time::OffsetDateTime::now_utc();
    let days = |n| now - time::Duration::days(n);
    let card = |kind, as_of| LinkCardDto {
        url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into(),
        kind,
        repo: String::new(),
        number: 0,
        title: "Fold a paper boat".into(),
        state: LinkCardState::Plain,
        assignees: Vec::new(),
        workflow: None,
        branch: None,
        name: None,
        author: None,
        lines: None,
        picture: Some(yapp_domain::LinkPictureId::new()),
        as_of,
    };
    use LinkCardKind::{Issue, Unknown, YouTube};
    let cards = vec![
        card(YouTube, days(31)),
        card(YouTube, days(28)),
        card(Issue, days(400)),
        // Whatever it's from may ask the same.
        card(Unknown, days(31)),
        // It would be too old before such cards are looked for again, a day from now.
        card(YouTube, days(29)),
    ];
    let mut m = msg(f.x, 1, &user("bob"), "a video");
    m.link_cards = Some(cards.clone());
    f.cache.apply_messages(vec![m]).await.unwrap();
    let kept = &cards[1..3];
    let view = f.cache.open_channel(f.x).unwrap();
    assert_eq!(view.rows(0..1).unwrap()[0].link_cards, kept);

    // Later on this device, without a connection.
    let pictures = f.cache.forget_old_link_cards(now).await.unwrap();
    assert_eq!(pictures, kept.iter().filter_map(|c| c.picture).collect());
    let db = rusqlite::Connection::open(f._dir.path().join("c.sqlite3")).unwrap();
    let held = || -> Option<String> {
        db.query_row("SELECT link_cards FROM messages", [], |r| r.get(0))
            .unwrap()
    };
    let held_now = || -> Vec<LinkCardDto> { serde_json::from_str(&held().unwrap()).unwrap() };
    assert_eq!(held_now(), kept);
    let later = now + time::Duration::days(1);
    let pictures = f.cache.forget_old_link_cards(later).await.unwrap();
    let stays = &cards[2..3];
    assert_eq!(pictures, stays.iter().filter_map(|c| c.picture).collect());
    assert_eq!(held_now(), stays, "gone a day before its 30 are over");

    // One that's here on its last day, as the app wasn't running, still shows; one past it not.
    let older = [card(YouTube, days(29)), card(YouTube, days(30))];
    let json = serde_json::to_string(&older).unwrap();
    db.execute("UPDATE messages SET link_cards = ?1", [json])
        .unwrap();
    let view = f.cache.open_channel(f.x).unwrap();
    assert_eq!(view.rows(0..1).unwrap()[0].link_cards, older[..1]);
}
