//! Muting a channel or conversation: your own setting, kept on the server so all your
//! devices show it. It changes nothing for anyone else.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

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
    async fn set_muted(&self, token: &str, ch: ChannelId, on: bool) -> StatusCode {
        let url = self.url(&format!("/v1/channels/{ch}/mute"));
        let req = if on {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        req.bearer_auth(token).send().await.unwrap().status()
    }

    /// Whether `ch` shows as muted in the listing (workspace channels and conversations).
    async fn muted(&self, token: &str, ch: ChannelId) -> Option<bool> {
        let r: ListWorkspacesResponse = self
            .get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap();
        let channels = r.workspaces.into_iter().flat_map(|w| w.channels);
        channels
            .map(|c| (c.id, c.muted))
            .chain(r.direct.into_iter().map(|d| (d.id, d.muted)))
            .find(|(id, _)| *id == ch)
            .map(|(_, m)| m)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn muting_is_yours_and_reaches_your_other_devices(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut bobs = c.gateway_with(&bob, &["resume.v1", "directory.v1"]).await;
    let mut alices = c.gateway_with(&alice, &["resume.v1", "directory.v1"]).await;

    assert_eq!(c.set_muted(&bob, ch, true).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.set_muted(&bob, ch, true).await,
        StatusCode::NO_CONTENT,
        "again"
    );
    assert_eq!(c.muted(&bob, ch).await, Some(true));
    assert_eq!(c.muted(&alice, ch).await, Some(false), "only for bob");
    support::next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    let quiet = tokio::time::timeout(Duration::from_millis(300), async {
        while let Some(Ok(m)) = alices.next().await {
            if let Message::Text(t) = m
                && t.contains("directory.changed")
            {
                return;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "alice isn't told");

    assert_eq!(c.set_muted(&bob, ch, false).await, StatusCode::NO_CONTENT);
    assert_eq!(c.muted(&bob, ch).await, Some(false));
}

#[sqlx::test(migrations = "./migrations")]
async fn you_mute_only_what_you_can_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (bob, carol) = (c.login("bob").await, c.login("carol").await);
    assert_eq!(
        c.set_muted(&carol, c.s.a_general, true).await,
        StatusCode::NOT_FOUND,
        "not in it"
    );
    assert_eq!(
        c.set_muted(&bob, c.s.a_private, true).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.set_muted(&bob, ChannelId::new(), true).await,
        StatusCode::NOT_FOUND
    );

    let r = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    assert_eq!(c.set_muted(&bob, dm, true).await, StatusCode::NO_CONTENT);
    assert_eq!(c.muted(&bob, dm).await, Some(true), "conversations too");
}
