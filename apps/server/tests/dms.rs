//! Direct messages (M1 slice 4b): 1:1 and small groups, outside any workspace.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId};
use yapp_protocol::http::{ListPeopleResponse, ListWorkspacesResponse, OpenDirectResponse};

impl Ctx {
    async fn open_dm(&self, token: &str, users: &[yapp_domain::UserId]) -> reqwest::Response {
        self.post_json(token, "/v1/dms", &json!({ "user_ids": users }))
            .await
    }

    async fn dm(&self, token: &str, users: &[yapp_domain::UserId]) -> ChannelId {
        let r = self.open_dm(token, users).await;
        assert_eq!(r.status(), StatusCode::OK);
        let body: OpenDirectResponse = r.json().await.unwrap();
        body.direct.id
    }

    async fn directs(&self, token: &str) -> Vec<ChannelId> {
        let l: ListWorkspacesResponse = self
            .get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap();
        l.direct.into_iter().map(|d| d.id).collect()
    }

    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> StatusCode {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": text});
        self.post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await
            .status()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn two_people_in_a_workspace_share_one_dm_that_no_one_else_sees(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let dm = c.dm(&alice, &[c.s.bob]).await;
    assert_eq!(
        c.dm(&bob, &[c.s.alice]).await,
        dm,
        "the same pair always gets the same DM"
    );
    assert_eq!(c.directs(&bob).await, vec![dm]);
    assert!(c.directs(&carol).await.is_empty());

    assert_eq!(c.say(&alice, dm, "hi bob").await, StatusCode::CREATED);
    assert_eq!(c.say(&bob, dm, "hi alice").await, StatusCode::CREATED);
    assert_eq!(c.say(&carol, dm, "let me in").await, StatusCode::NOT_FOUND);
    let r = c.get(&carol, &format!("/v1/channels/{dm}/messages")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn you_can_only_dm_people_you_share_a_workspace_with(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    // carol is only in workspace B: to alice she might as well not exist.
    let r = c.open_dm(&alice, &[c.s.carol]).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let people: ListPeopleResponse = c.get(&alice, "/v1/people").await.json().await.unwrap();
    let names: Vec<_> = people.people.iter().map(|p| p.username.as_str()).collect();
    assert_eq!(names, vec!["bob"], "people alice can message, not herself");
}

#[sqlx::test(migrations = "./migrations")]
async fn group_dms_are_small_and_named_by_their_members(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    assert_eq!(
        c.open_dm(&alice, &[]).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.dm(&alice, &[c.s.bob, c.s.alice]).await,
        c.dm(&alice, &[c.s.bob]).await,
        "naming yourself changes nothing"
    );
    let too_many: Vec<_> = (0..10).map(|_| yapp_domain::UserId::new()).collect();
    assert_eq!(
        c.open_dm(&alice, &too_many).await.status(),
        StatusCode::BAD_REQUEST
    );
}
