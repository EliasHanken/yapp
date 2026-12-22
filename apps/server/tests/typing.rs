//! Typing indicators: `POST /v1/channels/{id}/typing` tells the channel's other readers
//! that negotiated `typing.v1`, at most once every couple of seconds per person.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use sqlx::PgPool;
use support::{Ctx, Ws};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::gateway::ServerFrame;

impl Ctx {
    async fn typing(&self, token: &str, channel: ChannelId) -> StatusCode {
        self.http
            .post(self.url(&format!("/v1/channels/{channel}/typing")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }
}

/// The next `typing.started` within `wait`, skipping anything else.
async fn typed(ws: &mut Ws, wait: Duration) -> Option<(ChannelId, UserId)> {
    let pick = support::next_matching(ws, "typing.started", |f| match f {
        ServerFrame::TypingStarted {
            channel_id,
            user_id,
        } => Some((channel_id, user_id)),
        _ => None,
    });
    tokio::time::timeout(wait, pick).await.ok()
}

const QUIET: Duration = Duration::from_millis(300);
const WAIT: Duration = Duration::from_secs(2);

#[sqlx::test(migrations = "./migrations")]
async fn typing_reaches_the_other_readers_who_asked(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let features = ["resume.v1", "typing.v1"];
    let mut bobs = c.gateway_with(&bob, &features).await;
    let mut old = c.gateway(&bob).await;
    let mut alices = c.gateway_with(&alice, &features).await;
    let mut carols = c.gateway_with(&carol, &features).await;
    let ch = c.s.a_general;

    assert_eq!(c.typing(&alice, ch).await, StatusCode::NO_CONTENT);
    assert_eq!(typed(&mut bobs, WAIT).await, Some((ch, c.s.alice)));
    assert_eq!(typed(&mut alices, QUIET).await, None, "never about you");
    assert_eq!(typed(&mut old, QUIET).await, None, "only with typing.v1");
    assert_eq!(typed(&mut carols, QUIET).await, None, "not a reader");

    assert_eq!(c.typing(&alice, ch).await, StatusCode::NO_CONTENT);
    assert_eq!(
        typed(&mut bobs, QUIET).await,
        None,
        "a repeat this soon is dropped"
    );

    assert_eq!(
        c.typing(&carol, ch).await,
        StatusCode::NOT_FOUND,
        "can't see it"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn typing_in_a_blocked_conversation_goes_nowhere(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm: yapp_protocol::http::OpenDirectResponse = c
        .post_json(
            &alice,
            "/v1/dms",
            &serde_json::json!({ "user_ids": [c.s.bob] }),
        )
        .await
        .json()
        .await
        .unwrap();
    let mut alices = c.gateway_with(&alice, &["resume.v1", "typing.v1"]).await;
    let blocked = c
        .http
        .put(c.url(&format!("/v1/account/blocks/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(blocked.status().is_success());

    assert_eq!(c.typing(&bob, dm.direct.id).await, StatusCode::NO_CONTENT);
    assert_eq!(typed(&mut alices, QUIET).await, None);
}
