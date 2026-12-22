//! Server-side search (M1 slice 8): you find messages in channels you can read, and
//! nothing from anywhere else, ever.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::http::{MessageDto, OpenDirectResponse, SearchResponse};

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": text});
        let r = self
            .post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn search_raw(&self, token: &str, query: &[(&str, String)]) -> reqwest::Response {
        self.http
            .get(self.url("/v1/search"))
            .query(query)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn search(&self, token: &str, q: &str) -> Vec<MessageDto> {
        let r = self.search_raw(token, &[("q", q.to_owned())]).await;
        assert_eq!(r.status(), StatusCode::OK, "searching {q:?}");
        r.json::<SearchResponse>().await.unwrap().messages
    }
}

fn bodies(found: &[MessageDto]) -> Vec<&str> {
    found.iter().map(|m| m.body.as_str()).collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn finds_words_and_word_beginnings_newest_first(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    c.say(&alice, ch, "Board game night on Friday").await;
    c.say(&alice, ch, "unrelated chatter").await;
    c.say(&alice, ch, "Who brings the boardgames?").await;
    assert_eq!(
        bodies(&c.search(&alice, "board").await),
        vec!["Who brings the boardgames?", "Board game night on Friday"],
        "a word's beginning matches, newest first"
    );
    assert_eq!(
        bodies(&c.search(&alice, "GAME fri").await),
        vec!["Board game night on Friday"],
        "every word must match, any case"
    );
    assert!(c.search(&alice, "chess").await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn nothing_from_channels_you_cannot_read_ever_matches(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.say(&alice, c.s.a_general, "zebra in the open").await;
    c.say(&alice, c.s.a_private, "zebra behind closed doors")
        .await;
    c.say(&carol, c.s.b_general, "zebra in another workspace")
        .await;
    let r = c
        .post_json(&alice, "/v1/dms", &json!({"user_ids": [c.s.bob]}))
        .await;
    let dm: OpenDirectResponse = r.json().await.unwrap();
    c.say(&alice, dm.direct.id, "zebra between two people")
        .await;

    assert_eq!(
        bodies(&c.search(&alice, "zebra").await),
        vec![
            "zebra between two people",
            "zebra behind closed doors",
            "zebra in the open"
        ],
        "alice: everything but the workspace she isn't in"
    );
    assert_eq!(
        bodies(&c.search(&bob, "zebra").await),
        vec!["zebra between two people", "zebra in the open"],
        "bob: not the private channel, not the other workspace"
    );
    assert_eq!(
        bodies(&c.search(&carol, "zebra").await),
        vec!["zebra in another workspace"],
        "carol: only her own workspace"
    );

    // Removed from the workspace: its channels stop matching at once.
    let path = format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob);
    let r = c
        .http
        .delete(c.url(&path))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    assert_eq!(
        bodies(&c.search(&bob, "zebra").await),
        vec!["zebra between two people"],
        "a DM outlives the shared workspace"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn narrowing_to_a_channel_or_workspace(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.say(&alice, c.s.a_general, "lunch at noon").await;
    c.say(&alice, c.s.a_private, "lunch plans, secretly").await;
    let in_channel = |ch: ChannelId| vec![("q", "lunch".to_owned()), ("channel", ch.to_string())];
    let r = c.search_raw(&alice, &in_channel(c.s.a_private)).await;
    let found = r.json::<SearchResponse>().await.unwrap().messages;
    assert_eq!(bodies(&found), vec!["lunch plans, secretly"]);
    let r = c
        .search_raw(
            &alice,
            &[("q", "lunch".into()), ("workspace", c.s.ws_a.to_string())],
        )
        .await;
    assert_eq!(r.json::<SearchResponse>().await.unwrap().messages.len(), 2);

    // A channel or workspace you can't read looks like one that doesn't exist.
    let r = c.search_raw(&bob, &in_channel(c.s.a_private)).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c
        .search_raw(
            &bob,
            &[("q", "lunch".into()), ("workspace", c.s.ws_b.to_string())],
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn pages_go_back_in_time(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    for i in 0..5 {
        c.say(&alice, c.s.a_general, &format!("ping number {i}"))
            .await;
    }
    let page = |before: Option<MessageId>| {
        let mut q = vec![("q", "ping".to_owned()), ("limit", "2".to_owned())];
        if let Some(b) = before {
            q.push(("before", b.to_string()));
        }
        q
    };
    let first: SearchResponse = c
        .search_raw(&alice, &page(None))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        bodies(&first.messages),
        vec!["ping number 4", "ping number 3"]
    );
    assert!(first.has_more);
    let next: SearchResponse = c
        .search_raw(&alice, &page(Some(first.messages[1].id)))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        bodies(&next.messages),
        vec!["ping number 2", "ping number 1"]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn edits_and_deletes_are_searched_as_they_are_now(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let m = c.say(&alice, ch, "original wording").await;
    let gone = c.say(&alice, ch, "original but deleted").await;
    let path = |id: MessageId| c.url(&format!("/v1/channels/{ch}/messages/{id}"));
    c.http
        .patch(path(m.id))
        .bearer_auth(&alice)
        .json(&json!({"body": "revised wording"}))
        .send()
        .await
        .unwrap();
    c.http
        .delete(path(gone.id))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(c.search(&alice, "original").await.is_empty());
    assert_eq!(
        bodies(&c.search(&alice, "revised").await),
        vec!["revised wording"]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn odd_queries_are_handled_not_parsed(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    c.say(&alice, c.s.a_general, "it's fine & dandy (really)")
        .await;
    // Query syntax characters are just separators: never an error, never injected.
    for q in [
        "fine & dandy",
        "fine | !dandy",
        "'fine':* <-> (dandy",
        "dandy)",
    ] {
        assert_eq!(c.search(&alice, q).await.len(), 1, "{q:?}");
    }
    for q in ["", "  ", "&|!", "a"] {
        let r = c.search_raw(&alice, &[("q", q.to_owned())]).await;
        assert_eq!(
            r.status(),
            StatusCode::BAD_REQUEST,
            "{q:?} has nothing to search for"
        );
    }
    let long = "word ".repeat(100);
    let r = c.search_raw(&alice, &[("q", long)]).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "too long");
}

#[sqlx::test(migrations = "./migrations")]
async fn narrowed_to_one_author(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    c.say(&alice, ch, "release notes from alice").await;
    c.say(&bob, ch, "release notes from bob").await;
    let by = |author: yapp_domain::UserId| {
        vec![("q", "release".to_owned()), ("author", author.to_string())]
    };
    let r = c.search_raw(&alice, &by(c.s.bob)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let found = r.json::<SearchResponse>().await.unwrap().messages;
    assert_eq!(bodies(&found), vec!["release notes from bob"]);
    let r = c.search_raw(&alice, &by(c.s.carol)).await;
    let found = r.json::<SearchResponse>().await.unwrap().messages;
    assert!(found.is_empty(), "someone who said nothing here");
    let r = c
        .search_raw(
            &alice,
            &[("q", "release".into()), ("author", "nope".into())],
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "like any malformed id");
}
