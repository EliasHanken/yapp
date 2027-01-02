//! A forum's posts in the cache (forum slice 1b): each post is a cached root with its
//! title, listed by activity (posted, or the thread's last reply) or newest first,
//! offline as online; a post written offline queues with its title.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use time::OffsetDateTime;
use time::macros::datetime;
use yapp_client_core::cache::{Cache, DeliveryState, PostView};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ClientMessageId, MessageBody, MessageId, PostTitle,
    Role, Seq, UserId, WorkspaceId,
};
use yapp_protocol::forum::{ForumPostDto, ForumSort};
use yapp_protocol::http::{ChannelDto, MessageDto, ThreadDto, UserDto, WorkspaceDto};

struct Fx {
    dir: tempfile::TempDir,
    cache: Cache,
    forum: ChannelId,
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

fn at(minute: i64) -> OffsetDateTime {
    datetime!(2026-12-17 10:00:00 UTC) + time::Duration::minutes(minute)
}

/// Post `n` in `forum`, titled `title`, posted at minute `n`.
fn post(forum: ChannelId, n: i64, author: &UserDto, title: &str) -> MessageDto {
    MessageDto {
        forum_post: Some(ForumPostDto {
            title: Some(title.into()),
            last_activity_at: at(n),
        }),
        components: Vec::new(),
        id: MessageId::new(),
        channel_id: forum,
        seq: Some(seq(n)),
        author: author.clone(),
        client_message_id: ClientMessageId::new(),
        body: format!("about {title}"),
        created_at: at(n),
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
        forwarded: None,
        link_cards: None,
    }
}

/// The summary of `root`'s thread with `count` replies, the last at `minute`.
fn summary(root: &MessageDto, count: u32, minute: i64, rev: u64) -> ThreadDto {
    ThreadDto {
        root_id: root.id,
        channel_id: root.channel_id,
        last_seq: seq(i64::from(count)),
        reply_count: count,
        last_reply_at: at(minute),
        repliers: Vec::new(),
        rev,
    }
}

async fn fixture() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
    let ws = WorkspaceId::new();
    let forum = ChannelId::new();
    cache
        .upsert_directory(
            vec![WorkspaceDto {
                id: ws,
                name: "W".into(),
                role: Role::Member,
                sign_up_allowed: false,
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
                welcome_waits: false,
                everyone_moves: false,
                channels: vec![ChannelDto {
                    id: forum,
                    workspace_id: ws,
                    name: "help".into(),
                    kind: ChannelKind::Public,
                    medium: ChannelMedium::Forum,
                    latest_seq: Seq::ZERO,
                    last_read_seq: Seq::ZERO,
                    topic: String::new(),
                    muted: false,
                    muted_until: None,
                    slow_mode_s: 0,
                    room: None,
                    access: Default::default(),
                    repository: None,
                }],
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
        forum,
        me: user("me"),
        bob: user("bob"),
    }
}

fn titles(posts: &[PostView]) -> Vec<String> {
    posts
        .iter()
        .map(|p| p.title.clone().unwrap_or_else(|| "(deleted)".into()))
        .collect()
}

fn listed(f: &Fx, sort: ForumSort) -> Vec<String> {
    titles(&f.cache.forum_posts(f.forum, sort, 50).unwrap())
}

#[tokio::test]
async fn the_forum_list_sorts_by_activity_offline() {
    let f = fixture().await;
    let old = post(f.forum, 1, &f.bob, "Old");
    let mid = post(f.forum, 2, &f.bob, "Middle");
    let new = post(f.forum, 3, &f.bob, "New");
    f.cache
        .apply_messages(vec![old.clone(), mid.clone(), new.clone()])
        .await
        .unwrap();
    assert_eq!(listed(&f, ForumSort::Activity), ["New", "Middle", "Old"]);
    // A reply to the oldest (its summary, as `thread.updated` brings it) moves it up.
    f.cache.apply_thread(summary(&old, 1, 10, 4)).await.unwrap();
    assert_eq!(listed(&f, ForumSort::Activity), ["Old", "New", "Middle"]);
    assert_eq!(
        listed(&f, ForumSort::New),
        ["New", "Middle", "Old"],
        "newest first ignores replies"
    );
    let top = &f
        .cache
        .forum_posts(f.forum, ForumSort::Activity, 50)
        .unwrap()[0];
    assert_eq!(top.last_activity_ms, at(10).unix_timestamp() * 1000);
    assert_eq!(top.root.thread.as_ref().map(|t| t.reply_count), Some(1));
    // A page fetched later says where a post stands now: it moves too.
    let mut mid_now = mid.clone();
    mid_now.forum_post = Some(ForumPostDto {
        title: Some("Middle".into()),
        last_activity_at: at(20),
    });
    f.cache.apply_messages(vec![mid_now]).await.unwrap();
    assert_eq!(listed(&f, ForumSort::Activity), ["Middle", "Old", "New"]);
    // At most `limit`.
    assert_eq!(
        f.cache
            .forum_posts(f.forum, ForumSort::Activity, 2)
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn a_deleted_post_shows_only_while_it_has_replies_and_without_its_title() {
    let f = fixture().await;
    let quiet = post(f.forum, 1, &f.bob, "Quiet");
    let busy = post(f.forum, 2, &f.bob, "Offending");
    f.cache
        .apply_messages(vec![quiet.clone(), busy.clone()])
        .await
        .unwrap();
    f.cache.apply_thread(summary(&busy, 2, 5, 3)).await.unwrap();
    let gone = |m: &MessageDto| MessageDto {
        body: String::new(),
        deleted: true,
        rev: 9,
        forum_post: Some(ForumPostDto {
            title: None,
            last_activity_at: m.forum_post.as_ref().unwrap().last_activity_at,
        }),
        ..m.clone()
    };
    f.cache
        .apply_messages(vec![gone(&quiet), gone(&busy)])
        .await
        .unwrap();
    assert_eq!(listed(&f, ForumSort::Activity), ["(deleted)"]);
    let shown = &f
        .cache
        .forum_posts(f.forum, ForumSort::Activity, 50)
        .unwrap()[0];
    assert_eq!(shown.root.id, Some(busy.id));
    assert_eq!(shown.root.body, "");
}

#[tokio::test]
async fn a_post_queued_offline_keeps_its_title() {
    let f = fixture().await;
    f.cache
        .apply_messages(vec![post(f.forum, 1, &f.bob, "Earlier")])
        .await
        .unwrap();
    let key = ClientMessageId::new();
    let title = PostTitle::parse("ALSA crackles").unwrap();
    let body = MessageBody::parse("since the update").unwrap();
    let now = at(30).unix_timestamp() * 1000;
    f.cache
        .enqueue_post(f.forum, key, title, body, f.me.clone(), now)
        .await
        .unwrap();
    let posts = f
        .cache
        .forum_posts(f.forum, ForumSort::Activity, 50)
        .unwrap();
    assert_eq!(
        titles(&posts),
        ["ALSA crackles", "Earlier"],
        "pending, on top"
    );
    assert_eq!(posts[0].root.state, DeliveryState::Pending);
    let queued = f.cache.next_outbox(i64::MAX).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].title.as_deref(), Some("ALSA crackles"));
    assert_eq!(queued[0].thread_root, None);
    // Sent: the server's copy takes the pending row's place, title and all.
    let mut sent = post(f.forum, 2, &f.me, "ALSA crackles");
    sent.client_message_id = key;
    sent.created_at = at(31);
    sent.forum_post.as_mut().unwrap().last_activity_at = at(31);
    f.cache.apply_messages(vec![sent.clone()]).await.unwrap();
    let posts = f
        .cache
        .forum_posts(f.forum, ForumSort::Activity, 50)
        .unwrap();
    assert_eq!(titles(&posts), ["ALSA crackles", "Earlier"]);
    assert_eq!(posts[0].root.id, Some(sent.id));
    assert_eq!(posts[0].root.state, DeliveryState::Sent);
    assert!(f.cache.next_outbox(i64::MAX).unwrap().is_empty());
}

#[tokio::test]
async fn migration_29_to_30_keeps_unsent_messages() {
    let f = fixture().await;
    let path = f.dir.path().join("c.sqlite3");
    f.cache
        .enqueue_send(
            f.forum,
            ClientMessageId::new(),
            MessageBody::parse("unsent").unwrap(),
            f.me.clone(),
            1,
        )
        .await
        .unwrap();
    let Fx {
        dir: _dir,
        cache,
        forum,
        bob,
        ..
    } = f;
    cache.close().await;
    drop(cache);
    {
        // Back to the v29 shape.
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "DROP TABLE friends;
             DROP TABLE inbox_items; DROP TABLE inbox_changes;
             ALTER TABLE messages DROP COLUMN thread_read_seq;
             ALTER TABLE messages DROP COLUMN link_cards;
             ALTER TABLE messages DROP COLUMN link_cards_rev;
             DROP TABLE forum_posts;
             ALTER TABLE messages DROP COLUMN post_title;
             DROP TABLE voice_played;
             ALTER TABLE messages DROP COLUMN event;
             ALTER TABLE messages DROP COLUMN event_rev;
             ALTER TABLE workspaces DROP COLUMN standing;
             DROP TABLE section_channels;
             DROP TABLE channel_sections;
             DROP TABLE channel_opened; DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
         DROP INDEX messages_choice;
         ALTER TABLE messages DROP COLUMN agent_choice;
             PRAGMA user_version = 29;",
        )
        .unwrap();
    }
    let cache = Cache::open(&path).unwrap();
    let queued = cache.next_outbox(i64::MAX).unwrap();
    assert_eq!(queued.len(), 1, "still queued");
    assert_eq!(queued[0].body, "unsent");
    assert_eq!(queued[0].title, None);
    // And it holds posts now.
    cache
        .apply_messages(vec![post(forum, 1, &bob, "First")])
        .await
        .unwrap();
    assert_eq!(
        titles(&cache.forum_posts(forum, ForumSort::Activity, 50).unwrap()),
        ["First"]
    );
}
