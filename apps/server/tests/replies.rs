//! Replies: a message may answer an earlier one in the same channel. The reply carries
//! where the original is, never a copy of what it says.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ClientMessageId, MessageId};
use yapp_protocol::http::{HistoryResponse, MessageDto, ReplyRef};

async fn say(
    c: &Ctx,
    token: &str,
    ch: impl std::fmt::Display,
    text: &str,
    to: Option<MessageId>,
) -> reqwest::Response {
    let mut body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
    if let Some(to) = to {
        body["reply_to"] = json!(to);
    }
    c.post(token, ch, body).await
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reply_points_at_its_original(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let original: MessageDto = say(&c, &alice, ch, "lunch?", None)
        .await
        .json()
        .await
        .unwrap();

    let resp = say(&c, &bob, ch, "yes", Some(original.id)).await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let reply: MessageDto = resp.json().await.unwrap();
    let want = Some(ReplyRef {
        id: original.id,
        seq: original.seq,
        thread_seq: None,
    });
    assert_eq!(reply.reply_to, want);

    let history: HistoryResponse = c
        .get(&alice, &format!("/v1/channels/{ch}/messages"))
        .await
        .json()
        .await
        .unwrap();
    let shown: Vec<_> = history.messages.iter().map(|m| m.reply_to).collect();
    assert_eq!(shown, [None, want]);

    // The original's deletion leaves the reply pointing at it (shown as deleted).
    let gone = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", original.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(gone.status().is_success());
    let again = say(&c, &bob, ch, "still?", Some(original.id)).await;
    assert_eq!(
        again.status(),
        StatusCode::CREATED,
        "a queued reply still sends"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_a_message_in_the_same_channel_can_be_answered(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let elsewhere: MessageDto = say(&c, &alice, c.s.a_private, "secret", None)
        .await
        .json()
        .await
        .unwrap();
    let resp = say(&c, &alice, c.s.a_general, "re", Some(elsewhere.id)).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let resp = say(&c, &alice, c.s.a_general, "re", Some(MessageId::new())).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "no such message");
}
