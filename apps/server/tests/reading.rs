//! Read state over HTTP (M1 slice 6): where each person has read up to, per channel.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId, Seq};
use yapp_protocol::http::{ListWorkspacesResponse, OpenDirectResponse};

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": text});
        let r = self
            .post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
    }

    async fn mark_read(&self, token: &str, ch: ChannelId, seq: i64) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/channels/{ch}/read")))
            .bearer_auth(token)
            .json(&json!({ "seq": seq }))
            .send()
            .await
            .unwrap()
            .status()
    }

    /// Where `token`'s user has read `ch` up to, as their channel list says.
    async fn read_up_to(&self, token: &str, ch: ChannelId) -> Seq {
        let list: ListWorkspacesResponse = self
            .get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap();
        let channel = list
            .workspaces
            .iter()
            .flat_map(|w| &w.channels)
            .find(|c| c.id == ch);
        match channel {
            Some(c) => c.last_read_seq,
            None => {
                list.direct
                    .iter()
                    .find(|d| d.id == ch)
                    .expect("listed")
                    .last_read_seq
            }
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn reading_only_moves_forward_and_never_past_the_newest_message(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    for text in ["one", "two", "three"] {
        c.say(&alice, ch, text).await;
    }
    assert_eq!(c.read_up_to(&bob, ch).await, Seq::ZERO, "nothing read yet");

    assert_eq!(c.mark_read(&bob, ch, 2).await, StatusCode::NO_CONTENT);
    assert_eq!(c.read_up_to(&bob, ch).await, Seq::try_from(2).unwrap());
    assert_eq!(c.mark_read(&bob, ch, 1).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.read_up_to(&bob, ch).await,
        Seq::try_from(2).unwrap(),
        "never back"
    );
    assert_eq!(c.mark_read(&bob, ch, 99).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.read_up_to(&bob, ch).await,
        Seq::try_from(3).unwrap(),
        "clamped"
    );
    assert_eq!(
        c.read_up_to(&alice, ch).await,
        Seq::ZERO,
        "each person has their own"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_channels_you_can_read_take_a_read_mark(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    c.say(&alice, c.s.a_general, "hi").await;
    assert_eq!(
        c.mark_read(&carol, c.s.a_general, 1).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.mark_read(&alice, c.s.a_general, -1).await,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn conversations_keep_read_state_too(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    let dm: OpenDirectResponse = r.json().await.unwrap();
    c.say(&alice, dm.direct.id, "psst").await;
    assert_eq!(
        c.mark_read(&bob, dm.direct.id, 1).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.read_up_to(&bob, dm.direct.id).await,
        Seq::try_from(1).unwrap()
    );
}
