//! Forum channels, slice 1 (docs/plans/2026-12-17-forum.md): a forum holds posts, each a
//! thread root with a title and the channel's next seq; replies are its thread and move
//! it up the list; the list pages by activity without repeating or skipping a post; and
//! apps without `forum.v1` don't get forum messages in search, pins or saved.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::collections::HashSet;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{ChannelId, ClientMessageId, MessageId, WorkspaceId};
use yapp_protocol::forum::ForumPageResponse;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    CreateChannelResponse, FollowedThreadsResponse, MessageDto, PinsResponse, SavedResponse,
    SearchResponse,
};
use yapp_protocol::version::{FEATURES_HEADER, FORUM, THREADS, THREADS_FOLLOW};

/// What an app with forums names on every request.
fn forum_app() -> String {
    [THREADS, THREADS_FOLLOW, FORUM].join(", ")
}

impl Ctx {
    async fn forum(&self, token: &str, ws: WorkspaceId, name: &str, kind: &str) -> ChannelId {
        let r = self
            .post_json(
                token,
                &format!("/v1/workspaces/{ws}/channels"),
                &json!({ "name": name, "kind": kind, "medium": "forum" }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::OK, "making #{name}");
        let made: CreateChannelResponse = r.json().await.unwrap();
        assert_eq!(made.channel.medium.as_str(), "forum");
        made.channel.id
    }

    async fn new_post_raw(&self, token: &str, ch: ChannelId, body: Value) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{ch}/posts")))
            .bearer_auth(token)
            .header(FEATURES_HEADER, forum_app())
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn new_post(&self, token: &str, ch: ChannelId, title: &str, body: &str) -> MessageDto {
        let req = json!({
            "client_message_id": ClientMessageId::new(),
            "title": title,
            "body": body,
        });
        let r = self.new_post_raw(token, ch, req).await;
        assert_eq!(r.status(), StatusCode::CREATED, "posting {title:?}");
        r.json().await.unwrap()
    }

    async fn reply_in(
        &self,
        token: &str,
        ch: ChannelId,
        root: MessageId,
        text: &str,
    ) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{ch}/messages")))
            .bearer_auth(token)
            .header(FEATURES_HEADER, forum_app())
            .json(&json!({
                "client_message_id": ClientMessageId::new(),
                "body": text,
                "thread_root": root,
            }))
            .send()
            .await
            .unwrap()
    }

    async fn page_raw(
        &self,
        token: &str,
        ch: ChannelId,
        query: &[(&str, &str)],
    ) -> reqwest::Response {
        self.http
            .get(self.url(&format!("/v1/channels/{ch}/posts")))
            .query(query)
            .bearer_auth(token)
            .header(FEATURES_HEADER, forum_app())
            .send()
            .await
            .unwrap()
    }

    async fn page(&self, token: &str, ch: ChannelId, query: &[(&str, &str)]) -> ForumPageResponse {
        let r = self.page_raw(token, ch, query).await;
        assert_eq!(r.status(), StatusCode::OK, "listing {query:?}");
        r.json().await.unwrap()
    }

    /// The titles of the forum's first page by activity.
    async fn titles(&self, token: &str, ch: ChannelId) -> Vec<String> {
        titles(&self.page(token, ch, &[]).await.posts)
    }
}

fn titles(posts: &[MessageDto]) -> Vec<String> {
    posts
        .iter()
        .map(|m| m.forum_post.as_ref().unwrap().title.clone().unwrap())
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_post_is_a_root_with_a_channel_seq_and_a_title(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let post = c
        .new_post(&alice, help, "  ALSA crackles  ", "Since the update…")
        .await;
    assert_eq!(post.seq.map(|s| s.get()), Some(1), "the channel's next seq");
    assert_eq!(post.thread_root, None, "a root, not a reply");
    let forum_post = post.forum_post.as_ref().unwrap();
    assert_eq!(
        forum_post.title.as_deref(),
        Some("ALSA crackles"),
        "trimmed"
    );
    assert_eq!(forum_post.last_activity_at, post.created_at);
    assert_eq!(c.titles(&alice, help).await, ["ALSA crackles"]);
    // The same key again is the same post, not a second one.
    let key = ClientMessageId::new();
    let again = json!({ "client_message_id": key, "title": "Once", "body": "x" });
    let first: MessageDto = c
        .new_post_raw(&alice, help, again.clone())
        .await
        .json()
        .await
        .unwrap();
    let r = c.new_post_raw(&alice, help, again).await;
    assert_eq!(r.status(), StatusCode::OK, "replayed");
    assert_eq!(r.json::<MessageDto>().await.unwrap().id, first.id);
    assert_eq!(c.titles(&alice, help).await, ["Once", "ALSA crackles"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_forum_refuses_a_message_without_a_title(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let plain = json!({ "client_message_id": ClientMessageId::new(), "body": "hi" });
    let r = c.post(&alice, help, plain).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");
    for title in ["", "   ", &"a".repeat(101), "two\nlines", "evil\u{202E}txt"] {
        let req =
            json!({ "client_message_id": ClientMessageId::new(), "title": title, "body": "x" });
        let r = c.new_post_raw(&alice, help, req).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "title {title:?}");
    }
    // A post goes only in a forum.
    let req = json!({ "client_message_id": ClientMessageId::new(), "title": "Hi", "body": "x" });
    let r = c.new_post_raw(&alice, c.s.a_general, req).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "not a forum");
    // A forum has no running chat to also send a reply to.
    let post = c.new_post(&alice, help, "Q", "?").await;
    let r = c
        .post(
            &alice,
            help,
            json!({
                "client_message_id": ClientMessageId::new(),
                "body": "a",
                "thread_root": post.id,
                "also_in_channel": true,
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "also in a forum");
    assert!(c.titles(&alice, help).await == ["Q"], "nothing else got in");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reply_moves_the_post_to_the_top(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let old = c.new_post(&alice, help, "Old", "a").await;
    c.new_post(&alice, help, "New", "b").await;
    assert_eq!(c.titles(&bob, help).await, ["New", "Old"]);
    let r = c.reply_in(&bob, help, old.id, "me too").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let reply: MessageDto = r.json().await.unwrap();
    assert_eq!(reply.seq, None, "a reply stays in its post");
    let page = c.page(&bob, help, &[]).await;
    assert_eq!(titles(&page.posts), ["Old", "New"]);
    let top = &page.posts[0];
    assert_eq!(
        top.forum_post.as_ref().unwrap().last_activity_at,
        reply.created_at
    );
    assert_eq!(
        top.thread.as_ref().map(|t| t.reply_count),
        Some(1),
        "with its summary"
    );
    // Newest first ignores activity.
    let newest = c.page(&bob, help, &[("sort", "new")]).await;
    assert_eq!(titles(&newest.posts), ["New", "Old"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_does_not_count_as_activity(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let old = c.new_post(&alice, help, "Old", "a").await;
    c.new_post(&alice, help, "New", "b").await;
    let r = c
        .http
        .patch(c.url(&format!("/v1/channels/{help}/messages/{}", old.id)))
        .bearer_auth(&alice)
        .json(&json!({ "body": "a, edited" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let edited: MessageDto = r.json().await.unwrap();
    assert_eq!(
        edited.forum_post.as_ref().unwrap().title.as_deref(),
        Some("Old")
    );
    assert_eq!(c.titles(&alice, help).await, ["New", "Old"], "not bumped");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_post_loses_its_title_and_shows_only_with_replies(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let quiet = c.new_post(&alice, help, "Quiet", "a").await;
    let busy = c.new_post(&alice, help, "Offending title", "b").await;
    c.reply_in(&alice, help, busy.id, "r").await;
    for post in [&quiet, &busy] {
        let r = c
            .http
            .delete(c.url(&format!("/v1/channels/{help}/messages/{}", post.id)))
            .bearer_auth(&alice)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success());
    }
    let page = c.page(&alice, help, &[]).await;
    assert_eq!(page.posts.len(), 1, "the one with replies");
    assert_eq!(page.posts[0].id, busy.id);
    assert_eq!(
        page.posts[0].forum_post.as_ref().unwrap().title,
        None,
        "the title went too"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_forum_page_cursor_is_stable_under_new_activity(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let mut posts = Vec::new();
    for n in 0..7 {
        posts.push(c.new_post(&alice, help, &format!("P{n}"), "x").await);
    }
    let first = c.page(&alice, help, &[("limit", "3")]).await;
    assert_eq!(titles(&first.posts), ["P6", "P5", "P4"]);
    // Meanwhile a post on the next page and one already listed wake up, and a new one
    // comes: the live frames move them; the pages must neither repeat nor skip.
    c.reply_in(&alice, help, posts[2].id, "up").await;
    c.reply_in(&alice, help, posts[5].id, "up").await;
    c.new_post(&alice, help, "P7", "x").await;
    let mut seen: Vec<String> = titles(&first.posts);
    let mut cursor = first.next_cursor.clone();
    while let Some(before) = cursor {
        let next = c
            .page(&alice, help, &[("limit", "3"), ("before", &before)])
            .await;
        assert!(next.pinned.is_empty(), "pins on the first page only");
        seen.extend(titles(&next.posts));
        cursor = next.next_cursor;
    }
    let unique: HashSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), seen.len(), "no post twice: {seen:?}");
    // P2 left the pages (it's active after the first page was read); the live frame
    // put it at the top. Together they hold every post from before.
    let live: HashSet<String> = ["P2".to_owned(), "P7".to_owned()].into();
    for n in 0..7 {
        let title = format!("P{n}");
        assert!(
            seen.contains(&title) || live.contains(&title),
            "{title} skipped: {seen:?}"
        );
    }
    assert_eq!(seen, ["P6", "P5", "P4", "P3", "P1", "P0"]);
    // A cursor that isn't one of ours is refused.
    let r = c.page_raw(&alice, help, &[("before", "nonsense")]).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = c.page_raw(&alice, help, &[("limit", "0")]).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn posting_needs_post_access_and_reading_needs_read_access(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let carol = c.login("carol").await;
    let secret = c.forum(&alice, c.s.ws_a, "secret", "private").await;
    c.new_post(&alice, secret, "Plans", "x").await;
    for who in [&bob, &carol] {
        let r = c.page_raw(who, secret, &[]).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "reading");
        let req =
            json!({ "client_message_id": ClientMessageId::new(), "title": "Hi", "body": "x" });
        let r = c.new_post_raw(who, secret, req).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "posting");
    }
    // A public forum in another workspace is as hidden.
    let open = c.forum(&alice, c.s.ws_a, "open", "public").await;
    let r = c.page_raw(&carol, open, &[]).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // A text channel has no posts to list.
    let r = c.page_raw(&alice, c.s.a_general, &[]).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn search_pins_and_saved_leave_out_forum_messages_without_forum_v1(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let post = c
        .new_post(&alice, help, "Zebra crossing", "zebra stripes")
        .await;
    for path in [
        format!("/v1/channels/{help}/messages/{}/pin", post.id),
        format!("/v1/channels/{help}/messages/{}/saved", post.id),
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
    let get = |path: String, features: Option<String>| {
        let mut req = c.http.get(c.url(&path)).bearer_auth(&alice);
        if let Some(f) = features {
            req = req.header(FEATURES_HEADER, f);
        }
        req.send()
    };
    for (features, expect) in [
        (Some(forum_app()), 1),
        (Some(THREADS.to_owned()), 0),
        (None, 0),
    ] {
        let found: SearchResponse = get("/v1/search?q=zebra".into(), features.clone())
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(found.messages.len(), expect, "search with {features:?}");
        let pins: PinsResponse = get(format!("/v1/channels/{help}/pins"), features.clone())
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(pins.messages.len(), expect, "pins with {features:?}");
        let saved: SavedResponse = get("/v1/account/saved".into(), features.clone())
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(saved.messages.len(), expect, "saved with {features:?}");
    }
}

/// Review of #248: an app without forums mustn't be told of forum threads either, in
/// its Threads list or by `thread.state`: it has no such channel to open them in.
#[sqlx::test(migrations = "./migrations")]
async fn followed_forum_threads_reach_only_apps_with_forums(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let post = c.new_post(&alice, help, "Q", "?").await;
    let mut older = c.gateway_with(&alice, &[THREADS, THREADS_FOLLOW]).await;
    let mut newer = c
        .gateway_with(&alice, &[THREADS, THREADS_FOLLOW, FORUM])
        .await;
    // bob's reply makes alice, who posted, follow it.
    let r = c.reply_in(&bob, help, post.id, "me too").await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let state = support::next_matching(&mut newer, "thread.state", |f| match f {
        ServerFrame::ThreadState(s) => Some(s),
        _ => None,
    })
    .await;
    assert_eq!((state.root_id, state.following), (post.id, true));
    // Then a message in #general: by the time the older app has it, it would have had
    // the state before it.
    let hello = json!({ "client_message_id": ClientMessageId::new(), "body": "later" });
    assert!(
        c.post(&bob, c.s.a_general, hello)
            .await
            .status()
            .is_success()
    );
    let saw_state = support::next_matching(&mut older, "the later message", |f| match f {
        ServerFrame::ThreadState(_) => Some(true),
        ServerFrame::MessageCreated { .. } => Some(false),
        _ => None,
    })
    .await;
    assert!(!saw_state, "no thread.state about a forum post");
    // And the Threads list.
    let followed = |features: String| {
        c.http
            .get(c.url("/v1/account/threads"))
            .bearer_auth(&alice)
            .header(FEATURES_HEADER, features)
            .send()
    };
    let with: FollowedThreadsResponse = followed(forum_app()).await.unwrap().json().await.unwrap();
    assert_eq!(with.threads.len(), 1);
    assert_eq!(with.threads[0].root.id, post.id);
    let older_app = [THREADS, THREADS_FOLLOW].join(", ");
    let without: FollowedThreadsResponse = followed(older_app).await.unwrap().json().await.unwrap();
    assert!(without.threads.is_empty(), "{:?}", without.threads);
}

/// Review of #248: a scheduled message in a forum would have no title when it's due, so
/// it's refused when scheduled; a scheduled reply in a post is fine.
#[sqlx::test(migrations = "./migrations")]
async fn a_post_cant_be_scheduled_but_a_reply_can(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let help = c.forum(&alice, c.s.ws_a, "help", "public").await;
    let post = c.new_post(&alice, help, "Q", "?").await;
    let at = (time::OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let path = format!("/v1/channels/{help}/scheduled");
    let root = json!({ "client_message_id": ClientMessageId::new(), "body": "hi", "send_at": at });
    let r = c.post_json(&alice, &path, &root).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");
    let reply = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "later",
        "thread_root": post.id,
        "send_at": at,
    });
    let r = c.post_json(&alice, &path, &reply).await;
    assert_eq!(r.status(), StatusCode::CREATED);
}
