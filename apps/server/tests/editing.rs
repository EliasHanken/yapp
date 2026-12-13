//! Editing and deleting messages over HTTP (M1 slice 5).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::http::{HistoryResponse, MessageDto};

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": text});
        let r = self
            .post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn edit(
        &self,
        token: &str,
        ch: ChannelId,
        m: MessageId,
        text: &str,
    ) -> reqwest::Response {
        self.http
            .patch(self.url(&format!("/v1/channels/{ch}/messages/{m}")))
            .bearer_auth(token)
            .json(&json!({ "body": text }))
            .send()
            .await
            .unwrap()
    }

    async fn delete_message(&self, token: &str, ch: ChannelId, m: MessageId) -> StatusCode {
        self.http
            .delete(self.url(&format!("/v1/channels/{ch}/messages/{m}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn history_of(&self, token: &str, ch: ChannelId) -> Vec<MessageDto> {
        let h: HistoryResponse = self
            .get(token, &format!("/v1/channels/{ch}/messages"))
            .await
            .json()
            .await
            .unwrap();
        h.messages
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_author_edits_and_everyone_sees_the_new_text(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let m = c.say(&bob, ch, "helo").await;
    assert_eq!(m.rev, 0);
    assert!(m.edited_at.is_none());

    let r = c.edit(&bob, ch, m.id, "hello").await;
    assert_eq!(r.status(), StatusCode::OK);
    let edited: MessageDto = r.json().await.unwrap();
    assert_eq!(
        (edited.body.as_str(), edited.seq, edited.rev),
        ("hello", m.seq, 1)
    );
    assert!(edited.edited_at.is_some());
    assert_eq!(c.history_of(&alice, ch).await[0].body, "hello");

    assert_eq!(
        c.edit(&alice, ch, m.id, "mine now").await.status(),
        StatusCode::FORBIDDEN,
        "even the owner"
    );
    assert_eq!(
        c.edit(&carol, ch, m.id, "x").await.status(),
        StatusCode::NOT_FOUND,
        "outsider"
    );
    assert_eq!(
        c.edit(&bob, ch, m.id, "   ").await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.edit(&bob, c.s.b_general, m.id, "x").await.status(),
        StatusCode::NOT_FOUND,
        "wrong channel"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn authors_delete_their_own_and_owners_and_admins_delete_any(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mine = c.say(&bob, ch, "oops").await;
    let hers = c.say(&alice, ch, "hi").await;
    let spam = c.say(&bob, ch, "spam").await;

    assert_eq!(
        c.delete_message(&bob, ch, hers.id).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(c.delete_message(&bob, ch, mine.id).await, StatusCode::OK);
    assert_eq!(
        c.delete_message(&bob, ch, mine.id).await,
        StatusCode::OK,
        "idempotent"
    );
    assert_eq!(
        c.delete_message(&alice, ch, spam.id).await,
        StatusCode::OK,
        "the owner moderates"
    );

    let history = c.history_of(&alice, ch).await;
    let gone: Vec<_> = history
        .iter()
        .filter(|m| m.deleted)
        .map(|m| m.seq)
        .collect();
    assert_eq!(gone, vec![mine.seq, spam.seq]);
    assert!(
        history
            .iter()
            .filter(|m| m.deleted)
            .all(|m| m.body.is_empty()),
        "the text is gone"
    );
    assert_eq!(
        c.edit(&bob, ch, mine.id, "back").await.status(),
        StatusCode::NOT_FOUND
    );

    let gone_hers = c.say(&alice, ch, "gone").await;
    assert_eq!(
        c.delete_message(&alice, ch, gone_hers.id).await,
        StatusCode::OK
    );
    assert_eq!(
        c.delete_message(&bob, ch, gone_hers.id).await,
        StatusCode::FORBIDDEN,
        "already deleted or not, it isn't his to delete"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn in_a_conversation_people_delete_only_their_own(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    let dm: yapp_protocol::http::OpenDirectResponse = r.json().await.unwrap();
    let m = c.say(&bob, dm.direct.id, "secret").await;
    assert_eq!(
        c.delete_message(&alice, dm.direct.id, m.id).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.delete_message(&bob, dm.direct.id, m.id).await,
        StatusCode::OK
    );
}
