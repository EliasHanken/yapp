//! Threads (ADR-0015): replies under a message, with their own gap-free sequence and no
//! channel seq, so the channel's history, unread counts and older apps never see them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use yapp_domain::{ChannelId, ClientMessageId, MessageId, Seq};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, HistoryResponse, MessageDto, PinsResponse, SavedResponse,
    SearchResponse, ThreadPageResponse,
};
use yapp_protocol::version::{FEATURES_HEADER, THREADS};
use yapp_server::app::Config;

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    /// Post `text` in the thread under `root`, quoting `quote` if given.
    async fn reply_in(
        &self,
        token: &str,
        ch: ChannelId,
        root: MessageId,
        text: &str,
        quote: Option<MessageId>,
    ) -> reqwest::Response {
        self.reply_with_key(token, ch, root, text, quote, ClientMessageId::new())
            .await
    }

    async fn reply_with_key(
        &self,
        token: &str,
        ch: ChannelId,
        root: MessageId,
        text: &str,
        quote: Option<MessageId>,
        key: ClientMessageId,
    ) -> reqwest::Response {
        let mut body = json!({ "client_message_id": key, "body": text, "thread_root": root });
        if let Some(q) = quote {
            body["reply_to"] = json!(q);
        }
        self.post(token, ch, body).await
    }

    async fn replied(&self, token: &str, ch: ChannelId, root: MessageId, text: &str) -> MessageDto {
        let r = self.reply_in(token, ch, root, text, None).await;
        assert_eq!(r.status(), StatusCode::CREATED, "replying {text:?}");
        r.json().await.unwrap()
    }

    async fn history_page(&self, token: &str, ch: ChannelId, query: &str) -> HistoryResponse {
        self.get(token, &format!("/v1/channels/{ch}/messages{query}"))
            .await
            .json()
            .await
            .unwrap()
    }

    async fn thread_page(&self, token: &str, ch: ChannelId, root: MessageId) -> reqwest::Response {
        self.get(token, &format!("/v1/channels/{ch}/threads/{root}/messages"))
            .await
    }

    /// GET `path` as an app that speaks threads.
    async fn get_threaded(&self, token: &str, path: &str) -> reqwest::Response {
        self.http
            .get(self.url(path))
            .bearer_auth(token)
            .header(FEATURES_HEADER, THREADS)
            .send()
            .await
            .unwrap()
    }
}

fn bodies(messages: &[MessageDto]) -> Vec<&str> {
    messages.iter().map(|m| m.body.as_str()).collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_thread_reply_is_not_in_the_channel_history(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let reply = c.replied(&bob, ch, root.id, "in the thread").await;
    let after = c.say(&alice, ch, "after").await;

    assert_eq!(reply.seq, None, "no channel seq");
    assert_eq!(reply.thread_root, Some(root.id));
    assert_eq!(reply.thread_seq, Some(Seq::try_from(1).unwrap()));
    assert_eq!(
        after.seq,
        Some(Seq::try_from(2).unwrap()),
        "the channel's seqs stay gap-free"
    );

    // The latest page orders by seq descending, where Postgres puts NULLs first.
    for query in ["", "?before_seq=3", "?after_seq=0"] {
        let page = c.history_page(&alice, ch, query).await;
        assert_eq!(bodies(&page.messages), ["root", "after"], "{query:?}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_thread_page_has_its_root_and_replies_in_order(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    c.replied(&bob, ch, root.id, "one").await;
    c.replied(&alice, ch, root.id, "two").await;

    let r = c.thread_page(&alice, ch, root.id).await;
    assert_eq!(r.status(), StatusCode::OK);
    let page: ThreadPageResponse = r.json().await.unwrap();
    assert_eq!(page.root.id, root.id);
    assert_eq!(bodies(&page.messages), ["one", "two"]);
    assert!(!page.has_more);
    let thread = page.root.thread.expect("the root carries its summary");
    assert_eq!(thread.reply_count, 2);
    assert_eq!(thread.last_seq, Seq::try_from(2).unwrap());
    let repliers: Vec<_> = thread
        .repliers
        .iter()
        .map(|u| u.username.as_str())
        .collect();
    assert_eq!(repliers, ["alice", "bob"], "newest first");

    // The root in the channel's history carries the summary too.
    let history = c.history_page(&bob, ch, "").await;
    let summary = history.messages[0].thread.as_ref().expect("summary");
    assert_eq!(summary.reply_count, 2);

    // Pages by thread seq.
    let older: ThreadPageResponse = c
        .get(
            &alice,
            &format!(
                "/v1/channels/{ch}/threads/{}/messages?before_seq=2",
                root.id
            ),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(bodies(&older.messages), ["one"]);
    let newer: ThreadPageResponse = c
        .get(
            &alice,
            &format!(
                "/v1/channels/{ch}/threads/{}/messages?after_seq=1&limit=1",
                root.id
            ),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(bodies(&newer.messages), ["two"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn thread_seqs_have_no_gaps_under_concurrent_replies(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let sends = (0..20).map(|i| {
        let (c, token) = (&c, if i % 2 == 0 { &alice } else { &bob });
        async move {
            // Channel posts racing the thread replies take the same lock.
            if i % 5 == 0 {
                c.say(token, ch, &format!("channel {i}")).await;
            }
            c.replied(token, ch, root.id, &format!("reply {i}")).await
        }
    });
    let replies = futures_util::future::join_all(sends).await;
    let seqs: BTreeSet<i64> = replies
        .iter()
        .map(|m| m.thread_seq.unwrap().get())
        .collect();
    assert_eq!(seqs, (1..=20).collect::<BTreeSet<_>>());

    let page: ThreadPageResponse = c
        .thread_page(&alice, ch, root.id)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 20);
    assert_eq!(page.root.thread.unwrap().reply_count, 20);
}

#[sqlx::test(migrations = "./migrations")]
async fn replying_needs_post_access_and_a_root_in_this_channel(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;

    // Someone who can't read the channel learns nothing.
    let r = c.reply_in(&carol, ch, root.id, "hi", None).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.thread_page(&carol, ch, root.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.thread_page(&bob, ch, MessageId::new()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "no such root");

    // A root in another channel.
    let private = c.say(&alice, c.s.a_private, "secret").await;
    let r = c.reply_in(&alice, ch, private.id, "hi", None).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");
    let r = c.thread_page(&alice, ch, private.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "not this channel's");

    // A reply can't start a thread of its own.
    let reply = c.replied(&bob, ch, root.id, "first").await;
    let r = c.reply_in(&bob, ch, reply.id, "nested", None).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // Nor can a call's record.
    let call = MessageId::new();
    sqlx::query(
        "WITH s AS (UPDATE channels SET last_seq = last_seq + 1 WHERE id = $2 RETURNING last_seq)
         INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body, call)
         SELECT $1, $2, s.last_seq, $3, $4, 'Call', '{}'::jsonb FROM s",
    )
    .bind(call.as_uuid())
    .bind(ch.as_uuid())
    .bind(c.s.alice.as_uuid())
    .bind(ClientMessageId::new().as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c.reply_in(&bob, ch, call, "hi", None).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_quote_in_a_thread_must_be_in_that_thread_or_its_root(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let other = c.say(&alice, ch, "another root").await;
    let first = c.replied(&bob, ch, root.id, "first").await;
    let elsewhere = c.replied(&bob, ch, other.id, "elsewhere").await;

    let r = c
        .reply_in(&alice, ch, root.id, "re root", Some(root.id))
        .await;
    assert_eq!(r.status(), StatusCode::CREATED, "the root");
    let r = c
        .reply_in(&alice, ch, root.id, "re first", Some(first.id))
        .await;
    assert_eq!(r.status(), StatusCode::CREATED, "a reply in it");
    let quoted: MessageDto = r.json().await.unwrap();
    let quote = quoted.reply_to.unwrap();
    assert_eq!((quote.seq, quote.thread_seq), (None, first.thread_seq));

    let r = c.reply_in(&alice, ch, root.id, "x", Some(other.id)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "a channel message");
    let r = c
        .reply_in(&alice, ch, root.id, "x", Some(elsewhere.id))
        .await;
    assert_eq!(
        r.status(),
        StatusCode::BAD_REQUEST,
        "another thread's reply"
    );

    // And the channel can't quote a reply that is only in a thread: older apps would
    // get a quote without a seq.
    let body = json!({
        "client_message_id": ClientMessageId::new(), "body": "x", "reply_to": first.id
    });
    let r = c.post(&alice, ch, body).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_resent_key_returns_the_same_reply(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let other = c.say(&alice, ch, "other").await;
    let key = ClientMessageId::new();

    let first = c.reply_with_key(&bob, ch, root.id, "once", None, key).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first: MessageDto = first.json().await.unwrap();
    let again = c.reply_with_key(&bob, ch, root.id, "once", None, key).await;
    assert_eq!(again.status(), StatusCode::OK);
    let again: MessageDto = again.json().await.unwrap();
    assert_eq!(again, first);

    // The same key in another thread, or in the channel, is refused.
    let r = c
        .reply_with_key(&bob, ch, other.id, "once", None, key)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let body = json!({ "client_message_id": key, "body": "once" });
    assert_eq!(
        c.post(&bob, ch, body).await.status(),
        StatusCode::BAD_REQUEST
    );

    let page: ThreadPageResponse = c
        .thread_page(&alice, ch, root.id)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.root.thread.unwrap().reply_count, 1);
}

/// The next thread or message frame, skipping others (presence and the like).
async fn next_message_frame(ws: &mut Ws) -> ServerFrame {
    next_matching(ws, "a message frame", |f| match f {
        ServerFrame::MessageCreated { .. }
        | ServerFrame::MessageUpdated { .. }
        | ServerFrame::ReactionChanged(_)
        | ServerFrame::ThreadReply { .. }
        | ServerFrame::ThreadReplyUpdated { .. }
        | ServerFrame::ThreadUpdated { .. } => Some(f),
        _ => None,
    })
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn a_connection_without_threads_v1_gets_no_thread_frames(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut older = c.gateway(&bob).await;
    let mut newer = c.gateway_with(&bob, &["resume.v1", THREADS]).await;

    let root = c.say(&alice, ch, "root").await;
    let reply = c.replied(&alice, ch, root.id, "in the thread").await;
    // Edits, deletes and reactions on a thread-only reply are thread frames too.
    let edit = c
        .http
        .patch(c.url(&format!("/v1/channels/{ch}/messages/{}", reply.id)))
        .bearer_auth(&alice)
        .json(&json!({ "body": "edited" }))
        .send()
        .await
        .unwrap();
    assert_eq!(edit.status(), StatusCode::OK);
    let react = c
        .http
        .put(c.url(&format!(
            "/v1/channels/{ch}/messages/{}/reactions/%F0%9F%91%8D",
            reply.id
        )))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert!(react.status().is_success());
    let delete = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", reply.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(delete.status(), StatusCode::OK);
    // A marker the older connection does get, sent last.
    c.say(&alice, ch, "after").await;

    let mut seen = Vec::new();
    loop {
        match next_message_frame(&mut older).await {
            ServerFrame::MessageCreated { message } if message.body == "after" => break,
            ServerFrame::MessageCreated { message } => seen.push(message.body),
            other => panic!("the older connection got {other:?}"),
        }
    }
    assert_eq!(seen, ["root"]);

    let mut kinds = Vec::new();
    loop {
        match next_message_frame(&mut newer).await {
            ServerFrame::MessageCreated { message } if message.body == "after" => break,
            ServerFrame::MessageCreated { message } => {
                kinds.push(format!("created {}", message.body))
            }
            ServerFrame::ThreadReply { message } => kinds.push(format!("reply {}", message.body)),
            ServerFrame::ThreadUpdated { thread } => {
                kinds.push(format!("summary {}", thread.reply_count))
            }
            ServerFrame::ThreadReplyUpdated { message } => {
                kinds.push(format!("updated {:?}", message.body))
            }
            ServerFrame::ReactionChanged(_) => kinds.push("reaction".into()),
            ServerFrame::MessageUpdated { message } => {
                panic!("a thread reply came as message.updated: {message:?}")
            }
            _ => {}
        }
    }
    assert_eq!(
        kinds,
        [
            "created root",
            "reply in the thread",
            "summary 1",
            "updated \"edited\"",
            "reaction",
            "updated \"\"",
            "summary 0"
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_a_reply_lowers_the_count_not_last_seq(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut ws = c.gateway_with(&bob, &["resume.v1", THREADS]).await;
    let root = c.say(&alice, ch, "root").await;
    let first = c.replied(&alice, ch, root.id, "one").await;
    c.replied(&bob, ch, root.id, "two").await;
    let delete = |id: MessageId| {
        c.http
            .delete(c.url(&format!("/v1/channels/{ch}/messages/{id}")))
            .bearer_auth(&alice)
            .send()
    };
    assert_eq!(delete(first.id).await.unwrap().status(), StatusCode::OK);
    // Deleting it again changes nothing.
    assert_eq!(delete(first.id).await.unwrap().status(), StatusCode::OK);

    let page: ThreadPageResponse = c.thread_page(&bob, ch, root.id).await.json().await.unwrap();
    let thread = page.root.thread.expect("a summary");
    assert_eq!((thread.reply_count, thread.last_seq.get()), (1, 2));
    // Apps that speak threads hear of it, newer than the reply's summary.
    let mut summaries = Vec::new();
    while summaries.len() < 3 {
        if let ServerFrame::ThreadUpdated { thread } = next_message_frame(&mut ws).await {
            summaries.push((thread.reply_count, thread.rev));
        }
    }
    assert_eq!(summaries.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 2, 1]);
    assert!(
        summaries[2].1 > summaries[1].1,
        "a newer revision: {summaries:?}"
    );
}

/// Slice 7: a deleted root stays a tombstone carrying its summary, its thread still
/// opens, and replies still go in (one queued offline before the delete, say).
#[sqlx::test(migrations = "./migrations")]
async fn deleting_a_root_keeps_its_thread_open(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    c.replied(&bob, ch, root.id, "one").await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", root.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let tombstone: MessageDto = r.json().await.unwrap();
    assert!(tombstone.deleted && tombstone.body.is_empty());
    assert_eq!(
        tombstone.thread.map(|t| t.reply_count),
        Some(1),
        "its summary stays"
    );

    let page: ThreadPageResponse = c.thread_page(&bob, ch, root.id).await.json().await.unwrap();
    assert!(page.root.deleted);
    assert_eq!(bodies(&page.messages), ["one"]);
    let two = c.replied(&bob, ch, root.id, "two").await;
    assert_eq!(two.thread_seq.map(Seq::get), Some(2));
    let history = c.history_page(&bob, ch, "").await;
    let kept = history.messages.iter().find(|m| m.id == root.id).unwrap();
    assert_eq!(kept.thread.as_ref().map(|t| t.reply_count), Some(2));
}

/// Slice 7: an owner or admin deleting someone's reply in a thread is in the audit log,
/// saying it was in a thread; the text is never kept.
#[sqlx::test(migrations = "./migrations")]
async fn a_moderators_delete_in_a_thread_is_audited(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let rude = c.replied(&bob, ch, root.id, "something rude").await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", rude.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let log: AuditLogResponse = c
        .get(&alice, &format!("/v1/workspaces/{}/audit", c.s.ws_a))
        .await
        .json()
        .await
        .unwrap();
    let entry = &log.entries[0];
    assert_eq!(entry.action, AuditAction::MessageDeleted);
    assert_eq!(entry.target.as_ref().map(|u| u.id), Some(c.s.bob));
    assert_eq!(entry.detail, "#general, in a thread");
    assert!(!serde_json::to_string(&log).unwrap().contains("rude"));
}

#[sqlx::test(migrations = "./migrations")]
async fn search_pins_and_saved_show_thread_replies_only_to_apps_that_ask(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let reply = c.replied(&bob, ch, root.id, "zebra crossing").await;
    for path in [
        format!("/v1/channels/{ch}/messages/{}/pin", reply.id),
        format!("/v1/channels/{ch}/messages/{}/saved", reply.id),
    ] {
        let r = c
            .http
            .put(c.url(&path))
            .bearer_auth(&alice)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}");
    }

    for threaded in [false, true] {
        let get = |path: String| {
            let c = &c;
            let alice = &alice;
            async move {
                if threaded {
                    c.get_threaded(alice, &path).await
                } else {
                    c.get(alice, &path).await
                }
            }
        };
        let found: SearchResponse = get("/v1/search?q=zebra".into()).await.json().await.unwrap();
        let pins: PinsResponse = get(format!("/v1/channels/{ch}/pins"))
            .await
            .json()
            .await
            .unwrap();
        let saved: SavedResponse = get("/v1/account/saved".into()).await.json().await.unwrap();
        let want: &[&str] = if threaded { &["zebra crossing"] } else { &[] };
        assert_eq!(bodies(&found.messages), want, "search, threads {threaded}");
        assert_eq!(bodies(&pins.messages), want, "pins, threads {threaded}");
        assert_eq!(bodies(&saved.messages), want, "saved, threads {threaded}");
    }
}

/// The channel's current revision.
async fn last_rev(c: &Ctx, ch: ChannelId) -> u64 {
    let rev: i64 = sqlx::query_scalar("SELECT last_rev FROM channels WHERE id = $1")
        .bind(ch.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    rev as u64
}

/// What a reconnect replays, up to and with `channel.revised`.
async fn replayed(ws: &mut Ws) -> Vec<String> {
    let mut seen = Vec::new();
    loop {
        let frame = next_matching(ws, "a replayed frame", |f| match f {
            ServerFrame::MessageCreated { .. }
            | ServerFrame::MessageUpdated { .. }
            | ServerFrame::ThreadReply { .. }
            | ServerFrame::ThreadReplyUpdated { .. }
            | ServerFrame::ThreadUpdated { .. }
            | ServerFrame::ChannelReset { .. }
            | ServerFrame::ChannelRevised { .. } => Some(f),
            _ => None,
        })
        .await;
        seen.push(match frame {
            ServerFrame::ThreadUpdated { thread } => {
                format!("summary {} {}", thread.reply_count, thread.last_seq.get())
            }
            ServerFrame::ChannelReset { latest_seq, .. } => format!("reset {}", latest_seq.get()),
            ServerFrame::ChannelRevised { rev, .. } => {
                seen.push(format!("revised {rev}"));
                return seen;
            }
            other => format!("{other:?}"),
        });
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn resume_replays_changed_summaries_before_channel_revised(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let quiet = c.say(&alice, ch, "quiet").await;
    c.replied(&alice, ch, quiet.id, "before").await;
    let busy = c.say(&alice, ch, "busy").await;
    // Bob's app holds everything up to here, then goes away.
    let resume = BTreeMap::from([(ch, busy.seq.unwrap())]);
    let revisions = BTreeMap::from([(ch, last_rev(&c, ch).await)]);
    c.replied(&alice, ch, busy.id, "one").await;
    c.replied(&bob, ch, busy.id, "two").await;
    let now = last_rev(&c, ch).await;

    let mut ws = c
        .gateway_resuming(
            &bob,
            &["resume.v1", THREADS],
            resume.clone(),
            revisions.clone(),
        )
        .await;
    assert_eq!(
        replayed(&mut ws).await,
        ["summary 2 2".to_owned(), format!("revised {now}")],
        "only the summary that changed, newest, before the marker"
    );
    // An app without threads learns only that it's caught up.
    let mut older = c
        .gateway_resuming(&bob, &["resume.v1"], resume, revisions)
        .await;
    assert_eq!(replayed(&mut older).await, [format!("revised {now}")]);
}

#[sqlx::test(migrations = "./migrations")]
async fn thread_history_after_seq_backfills_in_order(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    for n in 1..=5 {
        c.replied(&alice, ch, root.id, &format!("r{n}")).await;
    }
    let page = |query: String| {
        let c = &c;
        let alice = &alice;
        async move {
            let r = c
                .get_threaded(
                    alice,
                    &format!("/v1/channels/{ch}/threads/{}/messages?{query}", root.id),
                )
                .await;
            assert_eq!(r.status(), StatusCode::OK);
            r.json::<ThreadPageResponse>().await.unwrap()
        }
    };
    // A device holding up to r2 catches up a page at a time, oldest first.
    let first = page("after_seq=2&limit=2".into()).await;
    assert_eq!(bodies(&first.messages), ["r3", "r4"]);
    assert!(first.has_more);
    let next = page("after_seq=4&limit=2".into()).await;
    assert_eq!(bodies(&next.messages), ["r5"]);
    assert!(!next.has_more);
    assert_eq!(
        next.root.thread.unwrap().last_seq,
        Seq::try_from(5).unwrap()
    );
}

/// A server that replays at most two changes per channel on resume.
async fn replaying_two(pool: PgPool) -> Ctx {
    let config = Config {
        replay_reset_threshold: 2,
        ..Config::default()
    };
    Ctx::with_config(pool, config).await
}

#[sqlx::test(migrations = "./migrations")]
async fn many_changed_summaries_reset_the_channel_instead_of_replaying(pool: PgPool) {
    let c = replaying_two(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut roots = Vec::new();
    for n in 0..3 {
        roots.push(c.say(&alice, ch, &format!("root {n}")).await);
    }
    let latest = roots[2].seq.unwrap();
    let resume = BTreeMap::from([(ch, latest)]);
    let revisions = BTreeMap::from([(ch, last_rev(&c, ch).await)]);
    // Three threads change while Bob is away: more than the server replays one by one.
    for root in &roots {
        c.replied(&alice, ch, root.id, "while away").await;
    }
    let now = last_rev(&c, ch).await;

    let mut ws = c
        .gateway_resuming(&bob, &["resume.v1", THREADS], resume, revisions)
        .await;
    assert_eq!(
        replayed(&mut ws).await,
        [format!("reset {}", latest.get()), format!("revised {now}")],
        "the newest page brings the summaries; older ones come when their thread opens"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reset_channel_gets_no_summary_replay(pool: PgPool) {
    let c = replaying_two(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let resume = BTreeMap::from([(ch, root.seq.unwrap())]);
    let revisions = BTreeMap::from([(ch, last_rev(&c, ch).await)]);
    c.replied(&alice, ch, root.id, "while away").await;
    // Too many messages to replay: the channel is reset, and its newest page has the
    // summary.
    let mut last = root;
    for n in 0..3 {
        last = c.say(&alice, ch, &format!("later {n}")).await;
    }
    let now = last_rev(&c, ch).await;

    let mut ws = c
        .gateway_resuming(&bob, &["resume.v1", THREADS], resume, revisions)
        .await;
    assert_eq!(
        replayed(&mut ws).await,
        [
            format!("reset {}", last.seq.unwrap().get()),
            format!("revised {now}")
        ]
    );
}

impl Ctx {
    /// Post `text` in the thread under `root` and in the channel too, quoting `quote`.
    async fn reply_also_in_channel(
        &self,
        token: &str,
        ch: ChannelId,
        root: MessageId,
        text: &str,
        quote: Option<MessageId>,
    ) -> reqwest::Response {
        let mut body = json!({
            "client_message_id": ClientMessageId::new(),
            "body": text,
            "thread_root": root,
            "also_in_channel": true,
        });
        if let Some(q) = quote {
            body["reply_to"] = json!(q);
        }
        self.post(token, ch, body).await
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn also_in_channel_takes_a_seq_and_a_thread_seq(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root = c.say(&alice, ch, "root").await;
    let only = c.replied(&bob, ch, root.id, "only here").await;

    let r = c
        .reply_also_in_channel(&bob, ch, root.id, "both", Some(root.id))
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let both: MessageDto = r.json().await.unwrap();
    assert_eq!(both.seq.map(|s| s.get()), Some(root.seq.unwrap().get() + 1));
    assert_eq!(both.thread_seq.map(|s| s.get()), Some(2));
    assert_eq!(both.thread_root, Some(root.id));
    let after = c.say(&alice, ch, "after").await;
    assert_eq!(
        after.seq.unwrap().get(),
        both.seq.unwrap().get() + 1,
        "no gap"
    );

    let history = c.history_page(&bob, ch, "").await;
    assert_eq!(bodies(&history.messages), ["root", "both", "after"]);
    let page: ThreadPageResponse = c.thread_page(&bob, ch, root.id).await.json().await.unwrap();
    assert_eq!(bodies(&page.messages), ["only here", "both"]);
    assert_eq!(page.root.thread.unwrap().reply_count, 2);

    // In the channel it may quote only what the channel shows (ADR-0015 decision 6).
    let r = c
        .reply_also_in_channel(&bob, ch, root.id, "quoting", Some(only.id))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");
    // Only a reply in a thread can also go to the channel.
    let alone = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "nowhere",
        "also_in_channel": true,
    });
    assert_eq!(
        c.post(&bob, ch, alone).await.status(),
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_resent_key_must_ask_for_the_same_place(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let ch = c.s.a_general;
    let root = c.say(&bob, ch, "root").await;
    let key = ClientMessageId::new();
    let send = |also: bool| {
        let body = json!({
            "client_message_id": key,
            "body": "once",
            "thread_root": root.id,
            "also_in_channel": also,
        });
        c.post(&bob, ch, body)
    };
    assert_eq!(send(true).await.status(), StatusCode::CREATED);
    assert_eq!(send(true).await.status(), StatusCode::OK, "replayed");
    assert_eq!(send(false).await.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_older_connection_gets_it_as_message_created(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut older = c.gateway(&bob).await;
    let mut newer = c.gateway_with(&bob, &["resume.v1", THREADS]).await;
    let root = c.say(&alice, ch, "root").await;
    let r = c
        .reply_also_in_channel(&alice, ch, root.id, "both", None)
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let both: MessageDto = r.json().await.unwrap();
    let delete = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", both.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(delete.status(), StatusCode::OK);
    c.say(&alice, ch, "after").await;

    let mut seen = Vec::new();
    loop {
        match next_message_frame(&mut older).await {
            ServerFrame::MessageCreated { message } if message.body == "after" => break,
            ServerFrame::MessageCreated { message } => {
                seen.push(format!("created {}", message.body))
            }
            ServerFrame::MessageUpdated { message } => {
                seen.push(format!("updated {:?}", message.body))
            }
            other => panic!("the older connection got {other:?}"),
        }
    }
    assert_eq!(seen, ["created root", "created both", "updated \"\""]);

    let mut kinds = Vec::new();
    loop {
        match next_message_frame(&mut newer).await {
            ServerFrame::MessageCreated { message } if message.body == "after" => break,
            ServerFrame::MessageCreated { message } => {
                kinds.push(format!("created {}", message.body))
            }
            ServerFrame::MessageUpdated { message } => {
                kinds.push(format!("updated {:?}", message.body))
            }
            ServerFrame::ThreadUpdated { thread } => {
                kinds.push(format!("summary {}", thread.reply_count))
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(
        kinds,
        [
            "created root",
            "created both",
            "summary 1",
            "updated \"\"",
            "summary 0"
        ]
    );
}
