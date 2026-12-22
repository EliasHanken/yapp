//! Saved messages: each person's own list, newest saved first, showing only messages
//! they can still read and that aren't deleted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::http::{MessageDto, SavedResponse};

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        self.post(token, ch, body).await.json().await.unwrap()
    }

    async fn save(&self, token: &str, ch: ChannelId, m: MessageId, on: bool) -> StatusCode {
        let url = self.url(&format!("/v1/channels/{ch}/messages/{m}/saved"));
        let req = if on {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        req.bearer_auth(token).send().await.unwrap().status()
    }

    async fn saved(&self, token: &str) -> Vec<String> {
        let r: SavedResponse = self
            .get(token, "/v1/account/saved")
            .await
            .json()
            .await
            .unwrap();
        r.messages.into_iter().map(|m| m.body).collect()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn your_saved_messages_newest_saved_first(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let first = c.say(&alice, ch, "first").await;
    let second = c.say(&alice, ch, "second").await;

    assert_eq!(
        c.save(&bob, ch, second.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.save(&bob, ch, first.id, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.save(&bob, ch, first.id, true).await,
        StatusCode::NO_CONTENT,
        "again"
    );
    assert_eq!(c.saved(&bob).await, ["first", "second"]);
    assert!(c.saved(&alice).await.is_empty(), "each person's own");

    assert_eq!(
        c.save(&bob, ch, first.id, false).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.saved(&bob).await, ["second"]);

    // Deleted: no longer listed.
    let gone = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", second.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(gone.status().is_success());
    assert!(c.saved(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn only_what_you_can_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let secret = c.say(&alice, c.s.a_private, "secret").await;
    assert_eq!(
        c.save(&bob, c.s.a_private, secret.id, true).await,
        StatusCode::NOT_FOUND
    );
    // Saved, then access lost: hidden.
    assert_eq!(
        c.save(&alice, c.s.a_private, secret.id, true).await,
        StatusCode::NO_CONTENT
    );
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1")
        .bind(c.s.a_private.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(c.saved(&alice).await.is_empty());
    let other = c.say(&alice, c.s.a_general, "x").await;
    assert_eq!(
        c.save(&alice, c.s.a_private, other.id, true).await,
        StatusCode::NOT_FOUND,
        "a message from another channel"
    );
}
