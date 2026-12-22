//! Pinned messages: a channel's shared list. Owners and admins pin in a workspace's
//! channels, anyone in a conversation pins there, and everyone who can read the channel
//! sees the list, newest pinned first, without deleted messages.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::http::{MessageDto, OpenDirectResponse, PinsResponse};

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        let r = self.post(token, ch, body).await;
        let (status, text) = (r.status(), r.text().await.unwrap());
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{status}: {text}"))
    }

    async fn pin(&self, token: &str, ch: ChannelId, m: MessageId, on: bool) -> StatusCode {
        let url = self.url(&format!("/v1/channels/{ch}/messages/{m}/pin"));
        let req = if on {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        req.bearer_auth(token).send().await.unwrap().status()
    }

    async fn pins(&self, token: &str, ch: ChannelId) -> Result<Vec<String>, StatusCode> {
        let r = self.get(token, &format!("/v1/channels/{ch}/pins")).await;
        if r.status() != StatusCode::OK {
            return Err(r.status());
        }
        let r: PinsResponse = r.json().await.unwrap();
        Ok(r.messages.into_iter().map(|m| m.body).collect())
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn admins_pin_and_everyone_who_reads_sees_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let rules = c.say(&bob, ch, "rules").await;
    let faq = c.say(&bob, ch, "faq").await;

    assert_eq!(
        c.pin(&bob, ch, rules.id, true).await,
        StatusCode::FORBIDDEN,
        "a member"
    );
    assert_eq!(
        c.pin(&alice, ch, rules.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.pin(&alice, ch, faq.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.pin(&alice, ch, faq.id, true).await,
        StatusCode::NO_CONTENT,
        "again"
    );
    assert_eq!(c.pins(&bob, ch).await.unwrap(), ["faq", "rules"]);

    assert_eq!(c.pin(&bob, ch, faq.id, false).await, StatusCode::FORBIDDEN);
    assert_eq!(
        c.pin(&alice, ch, faq.id, false).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.pins(&bob, ch).await.unwrap(), ["rules"]);

    // Deleted: no longer listed.
    let gone = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", rules.id)))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert!(gone.status().is_success());
    assert!(c.pins(&bob, ch).await.unwrap().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn only_where_you_can_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let secret = c.say(&alice, c.s.a_private, "secret").await;
    assert_eq!(
        c.pin(&alice, c.s.a_private, secret.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.pins(&bob, c.s.a_private).await,
        Err(StatusCode::NOT_FOUND)
    );
    assert_eq!(
        c.pins(&carol, c.s.a_general).await,
        Err(StatusCode::NOT_FOUND)
    );
    assert_eq!(
        c.pin(&carol, c.s.a_general, secret.id, true).await,
        StatusCode::NOT_FOUND,
        "not in the workspace"
    );
    assert_eq!(
        c.pin(&alice, c.s.a_general, secret.id, true).await,
        StatusCode::NOT_FOUND,
        "a message from another channel"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn anyone_in_a_conversation_pins(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    let m = c.say(&alice, dm, "address").await;
    assert_eq!(c.pin(&bob, dm, m.id, true).await, StatusCode::NO_CONTENT);
    assert_eq!(c.pins(&alice, dm).await.unwrap(), ["address"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_stops_pinning_in_that_conversation(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    let m = c.say(&alice, dm, "hello").await;
    let blocked = c
        .http
        .put(c.url(&format!("/v1/account/blocks/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(blocked.status().is_success());
    assert_eq!(
        c.pin(&bob, dm, m.id, true).await,
        StatusCode::FORBIDDEN,
        "blocked"
    );
    assert_eq!(
        c.pin(&alice, dm, m.id, true).await,
        StatusCode::FORBIDDEN,
        "blocker"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_channel_holds_at_most_fifty(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    for i in 0..yapp_server::pins::MAX_PER_CHANNEL {
        // Straight to the library: the HTTP route would rate-limit this many posts.
        let posted = yapp_server::messaging::post_message(
            &c.pool,
            c.s.alice,
            ch,
            ClientMessageId::new(),
            yapp_domain::MessageBody::parse(&format!("m{i}")).unwrap(),
        )
        .await
        .unwrap();
        let id = posted.message().unwrap().id;
        assert_eq!(c.pin(&alice, ch, id, true).await, StatusCode::NO_CONTENT);
    }
    let one_more = c.say(&alice, ch, "one more").await;
    assert_eq!(
        c.pin(&alice, ch, one_more.id, true).await,
        StatusCode::BAD_REQUEST
    );
}
