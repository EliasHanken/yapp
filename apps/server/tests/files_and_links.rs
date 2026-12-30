//! A channel's latest files and links, for the details panel: its own messages with a
//! file or a web address, newest first, for everyone who can read it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{AttachmentId, ChannelId, ClientMessageId, MessageId};
use yapp_protocol::http::{AttachmentDto, FilesAndLinksResponse, MessageDto};
use yapp_server::files_and_links::{LISTED, LOOKS_BACK};

impl Ctx {
    async fn upload(&self, token: &str, ch: ChannelId, name: &str) -> AttachmentId {
        let r = self
            .http
            .post(self.url(&format!("/v1/channels/{ch}/attachments")))
            .query(&[("name", name)])
            .bearer_auth(token)
            .body(b"some bytes".to_vec())
            .send()
            .await
            .unwrap();
        r.json::<AttachmentDto>().await.unwrap().id
    }

    async fn say(
        &self,
        token: &str,
        ch: ChannelId,
        text: &str,
        files: &[AttachmentId],
    ) -> MessageDto {
        let body = json!({
            "client_message_id": ClientMessageId::new(),
            "body": text,
            "attachment_ids": files,
        });
        let r = self.post(token, ch, body).await;
        let (status, text) = (r.status(), r.text().await.unwrap());
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{status}: {text}"))
    }

    async fn brought(&self, token: &str, ch: ChannelId) -> Result<Vec<MessageId>, StatusCode> {
        let r = self
            .get(token, &format!("/v1/channels/{ch}/files-and-links"))
            .await;
        if r.status() != StatusCode::OK {
            return Err(r.status());
        }
        let r: FilesAndLinksResponse = r.json().await.unwrap();
        Ok(r.messages.into_iter().map(|m| m.id).collect())
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn files_and_links_are_listed_newest_first_without_the_talk(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let cover = c.upload(&bob, ch, "cover.png").await;
    let file = c.say(&bob, ch, "", &[cover]).await;
    c.say(&alice, ch, "nice, very http", &[]).await;
    let link = (c.say(&alice, ch, "prices: HTTPS://print.example/a", &[])).await;
    assert_eq!(c.brought(&bob, ch).await.unwrap(), [link.id, file.id]);
    c.say(&alice, ch, "awww. that's all", &[]).await;
    let www = c.say(&alice, ch, "or www.print.example", &[]).await;
    let listed = [www.id, link.id, file.id];
    assert_eq!(c.brought(&bob, ch).await.unwrap(), listed);

    // Deleted: no longer listed.
    let gone = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", file.id)))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert!(gone.status().is_success());
    assert_eq!(c.brought(&bob, ch).await.unwrap(), [www.id, link.id]);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_for_those_who_can_read_the_channel(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let private = c.s.a_private;
    let link = c.say(&alice, private, "https://secret.example", &[]).await;
    assert_eq!(c.brought(&alice, private).await.unwrap(), [link.id]);
    let refused = Err(StatusCode::NOT_FOUND);
    assert_eq!(c.brought(&bob, private).await, refused);
    assert_eq!(c.brought(&carol, c.s.a_general).await, refused);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_long_channel_is_read_only_so_far_back(pool: PgPool) {
    let c = Ctx::new(pool.clone()).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let old = c.say(&alice, ch, "https://old.example", &[]).await;
    assert_eq!(c.brought(&alice, ch).await.unwrap(), [old.id]);
    // As after that many more messages: only how far along the channel is counts.
    let last = c.say(&alice, ch, "just talk", &[]).await;
    sqlx::query("UPDATE messages SET seq = seq + $2 WHERE id = $1")
        .bind(last.id.as_uuid())
        .bind(LOOKS_BACK)
        .execute(&pool)
        .await
        .unwrap();
    assert!(c.brought(&alice, ch).await.unwrap().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn at_most_so_many_are_listed(pool: PgPool) {
    let c = Ctx::new(pool.clone()).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    sqlx::query(
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body) \
         SELECT gen_random_uuid(), $1, 1000 + n, $2, gen_random_uuid(), 'http://n.example' \
         FROM generate_series(1, $3) n",
    )
    .bind(ch.as_uuid())
    .bind(c.s.alice.as_uuid())
    .bind(LISTED + 5)
    .execute(&pool)
    .await
    .unwrap();
    let listed = c.brought(&alice, ch).await.unwrap();
    assert_eq!(listed.len() as i64, LISTED);
}

#[sqlx::test(migrations = "./migrations")]
async fn one_that_takes_too_long_is_stopped(pool: PgPool) {
    let c = Ctx::new(pool.clone()).await;
    let alice = c.login("alice").await;
    let mut busy = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE attachments IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *busy)
        .await
        .unwrap();
    let answer = c.brought(&alice, c.s.a_general);
    let answer = tokio::time::timeout(Duration::from_secs(20), answer).await;
    assert_eq!(answer.unwrap(), Err(StatusCode::SERVICE_UNAVAILABLE));
    busy.rollback().await.unwrap();
    assert_eq!(c.brought(&alice, c.s.a_general).await, Ok(vec![]));
}
