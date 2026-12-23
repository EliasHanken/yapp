//! Following threads and reading them (ADR-0015, slice 6): starting a thread, replying in
//! it or being mentioned in it follows you; unfollowing sticks until you reply or are
//! mentioned again; read marks move forward only; and nothing of it reaches anyone else
//! or leaks a thread you can't read.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws, next_matching};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{FollowedThreadsResponse, MessageDto, ThreadStateDto};
use yapp_protocol::version::{FEATURES_HEADER, THREADS, THREADS_FOLLOW};
use yapp_server::app::Config;

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn replied(&self, token: &str, ch: ChannelId, root: MessageId, text: &str) {
        let body = json!({
            "client_message_id": ClientMessageId::new(),
            "body": text,
            "thread_root": root,
        });
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED, "replying {text:?}");
    }

    async fn follow(&self, token: &str, ch: ChannelId, root: MessageId, on: bool) -> StatusCode {
        let url = self.url(&format!("/v1/channels/{ch}/threads/{root}/follow"));
        let req = match on {
            true => self.http.put(url),
            false => self.http.delete(url),
        };
        req.bearer_auth(token).send().await.unwrap().status()
    }

    async fn read(&self, token: &str, ch: ChannelId, root: MessageId, seq: i64) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/channels/{ch}/threads/{root}/read")))
            .bearer_auth(token)
            .json(&json!({ "seq": seq }))
            .send()
            .await
            .unwrap()
            .status()
    }

    /// The threads `token`'s owner follows: each root's text and read mark.
    async fn followed(&self, token: &str) -> Vec<(String, i64)> {
        let r = self
            .http
            .get(self.url("/v1/account/threads"))
            .bearer_auth(token)
            .header(FEATURES_HEADER, THREADS)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let list: FollowedThreadsResponse = r.json().await.unwrap();
        list.threads
            .into_iter()
            .map(|t| (t.root.body, t.read_seq.get()))
            .collect()
    }
}

fn pair(text: &str, read: i64) -> (String, i64) {
    (text.to_owned(), read)
}

#[sqlx::test(migrations = "./migrations")]
async fn starting_replying_or_being_mentioned_follows_you(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let first = c.say(&alice, ch, "first").await;
    // Carol can't read #general: naming her follows her into nothing.
    c.replied(&alice, ch, first.id, "@Bob @carol have a look")
        .await;
    let second = c.say(&bob, ch, "second").await;
    c.replied(&alice, ch, second.id, "on it").await;

    // Newest activity first; your own reply is read.
    assert_eq!(
        c.followed(&alice).await,
        [pair("second", 1), pair("first", 1)]
    );
    // Bob was mentioned in the first, and started the second.
    assert_eq!(
        c.followed(&bob).await,
        [pair("second", 0), pair("first", 0)]
    );
    assert_eq!(c.followed(&carol).await, []);
    // A message alone, with no reply, is no thread to follow yet.
    c.say(&alice, ch, "no replies").await;
    assert_eq!(c.followed(&alice).await.len(), 2);
}

/// An `@name` in a code block is code: it follows no one into the thread.
#[sqlx::test(migrations = "./migrations")]
async fn a_mention_inside_a_code_block_notifies_no_one(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    c.replied(&alice, ch, root.id, "the command:\n```\nssh @bob\n```")
        .await;
    assert_eq!(c.followed(&bob).await, [], "only code named him");
    c.replied(&alice, ch, root.id, "```\nnever closed @bob")
        .await;
    assert_eq!(c.followed(&bob).await, []);
    c.replied(&alice, ch, root.id, "@bob, outside it").await;
    assert_eq!(c.followed(&bob).await, [pair("root", 0)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn unfollowing_sticks_until_you_reply_or_are_mentioned(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    c.replied(&bob, ch, root.id, "one").await;
    assert_eq!(
        c.follow(&bob, ch, root.id, false).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.followed(&bob).await, []);

    c.replied(&alice, ch, root.id, "two").await;
    assert_eq!(c.followed(&bob).await, [], "others' replies don't");
    c.replied(&alice, ch, root.id, "@bob three").await;
    assert_eq!(c.followed(&bob).await, [pair("root", 1)], "a mention does");

    assert_eq!(
        c.follow(&bob, ch, root.id, false).await,
        StatusCode::NO_CONTENT
    );
    c.replied(&bob, ch, root.id, "four").await;
    assert_eq!(c.followed(&bob).await, [pair("root", 4)], "a reply does");
    // Following by hand, twice, is still following.
    assert_eq!(
        c.follow(&alice, ch, root.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.follow(&alice, ch, root.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.followed(&alice).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_thread_read_mark_only_moves_forward_and_not_past_last_seq(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    assert_eq!(
        c.follow(&bob, ch, root.id, true).await,
        StatusCode::NO_CONTENT
    );
    for text in ["one", "two", "three"] {
        c.replied(&alice, ch, root.id, text).await;
    }
    assert_eq!(c.read(&bob, ch, root.id, 2).await, StatusCode::NO_CONTENT);
    assert_eq!(c.followed(&bob).await, [pair("root", 2)]);
    assert_eq!(c.read(&bob, ch, root.id, 1).await, StatusCode::NO_CONTENT);
    assert_eq!(c.followed(&bob).await, [pair("root", 2)], "never back");
    assert_eq!(c.read(&bob, ch, root.id, 99).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.followed(&bob).await,
        [pair("root", 3)],
        "never past the last"
    );

    // Reading a thread doesn't follow it.
    let other = c.say(&alice, ch, "other").await;
    c.replied(&alice, ch, other.id, "reply").await;
    assert_eq!(c.read(&bob, ch, other.id, 1).await, StatusCode::NO_CONTENT);
    assert_eq!(c.followed(&bob).await.len(), 1);
    // Not a root here, or not readable: no such thread.
    let missing = MessageId::new();
    assert_eq!(c.read(&bob, ch, missing, 1).await, StatusCode::NOT_FOUND);
    let private = c.say(&alice, c.s.a_private, "secret").await;
    c.replied(&alice, c.s.a_private, private.id, "psst").await;
    assert_eq!(
        c.read(&bob, c.s.a_private, private.id, 1).await,
        StatusCode::NOT_FOUND
    );
}

/// A reply the server sends later (scheduled here), or one that waited in its author's
/// app, says nothing about what came meanwhile: that stays unread.
#[sqlx::test(migrations = "./migrations")]
async fn a_reply_reads_no_more_of_a_thread_than_its_author_had(pool: PgPool) {
    let quick = Config {
        scheduled_every: Duration::from_millis(50),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, quick).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    c.replied(&alice, ch, root.id, "one").await;
    assert_eq!(c.read(&bob, ch, root.id, 1).await, StatusCode::NO_CONTENT);
    let tomorrow = (OffsetDateTime::now_utc() + time::Duration::DAY).format(&Rfc3339);
    let later = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "scheduled",
        "thread_root": root.id,
        "send_at": tomorrow.unwrap(),
    });
    let path = format!("/v1/channels/{ch}/scheduled");
    let r = c.post_json(&bob, &path, &later).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    c.replied(&alice, ch, root.id, "two").await;
    c.replied(&alice, ch, root.id, "three").await;
    sqlx::query("UPDATE scheduled_messages SET send_at = now()")
        .execute(&c.pool)
        .await
        .unwrap();
    // Replying follows, so it's listed once it's sent.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while c.followed(&bob).await.is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "never sent");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(c.followed(&bob).await, [pair("root", 1)]);

    let queued = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "from the train",
        "thread_root": root.id,
        "thread_read_seq": 2,
    });
    let r = c.post(&bob, ch, queued).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(c.followed(&bob).await, [pair("root", 2)]);
    c.replied(&bob, ch, root.id, "all caught up").await;
    assert_eq!(c.followed(&bob).await, [pair("root", 6)]);
}

/// The next `thread.state` or `message.created` frame.
async fn next_state_or_message(ws: &mut Ws) -> Result<ThreadStateDto, String> {
    next_matching(ws, "a state or message", |f| match f {
        ServerFrame::ThreadState(state) => Some(Ok(state)),
        ServerFrame::MessageCreated { message } => Some(Err(message.body)),
        _ => None,
    })
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn thread_state_goes_only_to_your_connections(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let follows = ["resume.v1", THREADS, THREADS_FOLLOW];
    let mut bobs = c.gateway_with(&bob, &follows).await;
    let mut bobs_older = c.gateway(&bob).await;
    // Speaks threads but not follows: a thread.state would be a frame it doesn't know.
    let mut bobs_threads_only = c.gateway_with(&bob, &["resume.v1", THREADS]).await;
    let mut alices = c.gateway_with(&alice, &follows).await;

    assert_eq!(
        c.follow(&bob, ch, root.id, true).await,
        StatusCode::NO_CONTENT
    );
    let followed = next_state_or_message(&mut bobs).await.unwrap();
    assert_eq!(
        (
            followed.root_id,
            followed.following,
            followed.read_seq.get()
        ),
        (root.id, true, 0)
    );
    // Bob's reply tells his devices he has read up to it, and Alice's that she follows
    // the thread she started.
    c.replied(&bob, ch, root.id, "mine").await;
    let read = next_state_or_message(&mut bobs).await.unwrap();
    assert_eq!((read.following, read.read_seq.get()), (true, 1));
    let alice_followed = next_state_or_message(&mut alices).await.unwrap();
    assert_eq!(
        (alice_followed.root_id, alice_followed.following),
        (root.id, true),
        "she started the thread"
    );
    assert_eq!(c.read(&bob, ch, root.id, 1).await, StatusCode::NO_CONTENT);

    c.say(&alice, ch, "after").await;
    assert_eq!(
        next_state_or_message(&mut bobs).await,
        Err("after".into()),
        "not moved, not sent"
    );
    assert_eq!(
        next_state_or_message(&mut alices).await,
        Err("after".into())
    );
    // An app that doesn't speak follows gets none of it.
    assert_eq!(
        next_state_or_message(&mut bobs_older).await,
        Err("after".into())
    );
    assert_eq!(
        next_state_or_message(&mut bobs_threads_only).await,
        Err("after".into()),
        "threads.v1 without threads.follow.v1"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn account_threads_lists_only_readable_followed_threads(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let open = c.say(&alice, c.s.a_general, "open").await;
    c.replied(&alice, c.s.a_general, open.id, "reply").await;
    let secret = c.say(&alice, c.s.a_private, "secret").await;
    c.replied(&alice, c.s.a_private, secret.id, "psst").await;
    assert_eq!(
        c.followed(&alice).await,
        [pair("secret", 1), pair("open", 1)]
    );

    // Following a thread you can't read is no such thread.
    for token in [&bob, &carol] {
        assert_eq!(
            c.follow(token, c.s.a_private, secret.id, true).await,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        c.follow(&carol, c.s.a_general, open.id, true).await,
        StatusCode::NOT_FOUND
    );
    // Nor is following a reply, or a message elsewhere, as a thread.
    assert_eq!(
        c.follow(&bob, c.s.a_private, open.id, true).await,
        StatusCode::NOT_FOUND
    );

    // A follow left from when Bob could read it (say he was in #private) stays hidden.
    sqlx::query(
        "INSERT INTO thread_follows (user_id, root_id, channel_id, following, read_seq) \
         VALUES ($1, $2, $3, true, 0)",
    )
    .bind(c.s.bob.as_uuid())
    .bind(secret.id.as_uuid())
    .bind(c.s.a_private.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    assert_eq!(
        c.follow(&bob, c.s.a_general, open.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.followed(&bob).await, [pair("open", 0)]);
}

/// Review of #218: threads from before following existed are followed by their people
/// once the backfill runs (as on deploy), each read up to where the thread stood, so
/// nothing old lights up as unread.
#[sqlx::test(migrations = "./migrations")]
async fn threads_from_before_following_are_followed_by_their_people(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "old root").await;
    c.replied(&bob, ch, root.id, "old reply").await;
    c.replied(&bob, ch, root.id, "another").await;
    // As before the table existed: nobody follows anything.
    sqlx::query("DELETE FROM thread_follows")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.followed(&alice).await, []);

    sqlx::raw_sql(include_str!(
        "../migrations/0040_thread_follows_backfill.sql"
    ))
    .execute(&c.pool)
    .await
    .unwrap();
    assert_eq!(
        c.followed(&alice).await,
        [pair("old root", 2)],
        "its author"
    );
    assert_eq!(c.followed(&bob).await, [pair("old root", 2)], "a replier");
}

/// Review of #218: the root's author follows on any reply while they haven't unfollowed,
/// not only on the first one; an explicit Unfollow is kept.
#[sqlx::test(migrations = "./migrations")]
async fn a_later_reply_follows_the_author_unless_they_unfollowed(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    c.replied(&bob, ch, root.id, "one").await;
    // Alice's follow lost (a thread from before following, never backfilled for her).
    sqlx::query("DELETE FROM thread_follows WHERE user_id = $1")
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    // Reading it alone doesn't count as unfollowing.
    assert_eq!(c.read(&alice, ch, root.id, 1).await, StatusCode::NO_CONTENT);
    c.replied(&bob, ch, root.id, "two").await;
    assert_eq!(
        c.followed(&alice).await,
        [pair("root", 1)],
        "followed again"
    );

    assert_eq!(
        c.follow(&alice, ch, root.id, false).await,
        StatusCode::NO_CONTENT
    );
    c.replied(&bob, ch, root.id, "three").await;
    assert_eq!(c.followed(&alice).await, [], "her Unfollow holds");
    // Following again by hand clears it.
    assert_eq!(
        c.follow(&alice, ch, root.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.followed(&alice).await.len(), 1);
}
