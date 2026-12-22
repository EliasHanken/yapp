//! Channel topics: one line under a channel's name. Owners and admins set them in a
//! workspace's channels; everyone who can read the channel sees them, live with
//! `directory.v1`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::ChannelId;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ListWorkspacesResponse, OpenDirectResponse};

impl Ctx {
    async fn set_topic(&self, token: &str, ch: ChannelId, topic: &str) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/channels/{ch}/topic")))
            .bearer_auth(token)
            .json(&json!({ "topic": topic }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn topic(&self, token: &str, ch: ChannelId) -> Option<String> {
        let r: ListWorkspacesResponse = self
            .get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap();
        r.workspaces
            .into_iter()
            .flat_map(|w| w.channels)
            .find(|c| c.id == ch)
            .map(|c| c.topic)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn admins_set_the_topic_and_readers_see_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    assert_eq!(c.topic(&bob, ch).await.as_deref(), Some(""));
    let mut bobs = c.gateway_with(&bob, &["resume.v1", "directory.v1"]).await;

    assert_eq!(
        c.set_topic(&alice, ch, "  Release on Friday  ").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.topic(&bob, ch).await.as_deref(),
        Some("Release on Friday"),
        "trimmed"
    );
    support::next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;

    assert_eq!(
        c.set_topic(&bob, ch, "mine now").await,
        StatusCode::FORBIDDEN,
        "a member"
    );
    assert_eq!(
        c.set_topic(&alice, ch, "").await,
        StatusCode::NO_CONTENT,
        "cleared"
    );
    assert_eq!(c.topic(&bob, ch).await.as_deref(), Some(""));
    // The connection stays open throughout.
    assert!(!matches!(
        tokio::time::timeout(std::time::Duration::from_millis(200), bobs.next()).await,
        Ok(None | Some(Ok(Message::Close(_))))
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn one_short_line_in_a_channel_you_can_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let long = "x".repeat(251);
    assert_eq!(
        c.set_topic(&alice, ch, &long).await,
        StatusCode::BAD_REQUEST,
        "too long"
    );
    assert_eq!(
        c.set_topic(&alice, ch, "two\nlines").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.set_topic(&carol, ch, "hi").await,
        StatusCode::NOT_FOUND,
        "not in it"
    );
    assert_eq!(
        c.set_topic(&bob, c.s.a_private, "hi").await,
        StatusCode::NOT_FOUND
    );

    let r = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    assert_eq!(
        c.set_topic(&bob, dm, "hi").await,
        StatusCode::BAD_REQUEST,
        "conversations have no topic"
    );
}
