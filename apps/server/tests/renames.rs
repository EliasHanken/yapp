//! Renaming a workspace channel: owners and admins only; everyone who can read it sees
//! the new name, live with `directory.v1`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::ChannelId;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ListWorkspacesResponse, OpenDirectResponse};

impl Ctx {
    async fn rename(&self, token: &str, ch: ChannelId, name: &str) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/channels/{ch}/name")))
            .bearer_auth(token)
            .json(&json!({ "name": name }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn name_of(&self, token: &str, ch: ChannelId) -> Option<String> {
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
            .map(|c| c.name)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn admins_rename_and_readers_see_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut bobs = c.gateway_with(&bob, &["resume.v1", "directory.v1"]).await;

    assert_eq!(
        c.rename(&alice, ch, "town-square").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.name_of(&bob, ch).await.as_deref(), Some("town-square"));
    support::next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    assert_eq!(
        c.rename(&alice, ch, "town-square").await,
        StatusCode::NO_CONTENT,
        "its own name again"
    );
    assert_eq!(
        c.rename(&bob, ch, "mine").await,
        StatusCode::FORBIDDEN,
        "a member"
    );
    assert_eq!(c.name_of(&bob, ch).await.as_deref(), Some("town-square"));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_valid_free_name_in_a_channel_you_can_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    assert_eq!(
        c.rename(&alice, ch, "private").await,
        StatusCode::CONFLICT,
        "taken"
    );
    assert_eq!(
        c.rename(&alice, ch, "Not Valid!").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.rename(&carol, ch, "hi").await,
        StatusCode::NOT_FOUND,
        "not in it"
    );
    assert_eq!(
        c.rename(&bob, c.s.a_private, "hi").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(c.name_of(&alice, ch).await.as_deref(), Some("general"));

    let r = c
        .post_json(&bob, "/v1/dms", &json!({ "user_ids": [c.s.alice] }))
        .await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    assert_eq!(
        c.rename(&bob, dm, "hi").await,
        StatusCode::BAD_REQUEST,
        "conversations have no name"
    );
}
