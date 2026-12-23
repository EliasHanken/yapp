//! Removing people from workspaces and private channels (M1 slice 4c).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::http::{ListChannelMembersResponse, ListWorkspacesResponse};

impl Ctx {
    async fn call(&self, method: reqwest::Method, token: &str, path: &str) -> StatusCode {
        self.http
            .request(method, self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn remove(&self, token: &str, ws: WorkspaceId, user: UserId) -> StatusCode {
        let path = format!("/v1/workspaces/{ws}/members/{user}");
        self.call(reqwest::Method::DELETE, token, &path).await
    }

    async fn add_to_channel(&self, token: &str, ch: ChannelId, user: UserId) -> StatusCode {
        let path = format!("/v1/channels/{ch}/members/{user}");
        self.call(reqwest::Method::PUT, token, &path).await
    }

    async fn remove_from_channel(&self, token: &str, ch: ChannelId, user: UserId) -> StatusCode {
        let path = format!("/v1/channels/{ch}/members/{user}");
        self.call(reqwest::Method::DELETE, token, &path).await
    }

    async fn sees(&self, token: &str, ch: ChannelId) -> bool {
        let l: ListWorkspacesResponse = self
            .get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap();
        l.workspaces
            .iter()
            .flat_map(|w| &w.channels)
            .any(|c| c.id == ch)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_owner_removes_a_member_who_then_sees_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(
        c.add_to_channel(&alice, c.s.a_private, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    assert!(c.sees(&bob, c.s.a_private).await);

    assert_eq!(
        c.remove(&alice, c.s.ws_a, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    assert!(!c.sees(&bob, c.s.a_general).await);
    let r = c
        .get(&bob, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Rejoining later must not bring back old private-channel access.
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(c.s.ws_a.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(c.sees(&bob, c.s.a_general).await);
    assert!(
        !c.sees(&bob, c.s.a_private).await,
        "private access ended with the membership"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn who_may_remove_whom(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    assert_eq!(
        c.remove(&carol, c.s.ws_a, c.s.bob).await,
        StatusCode::NOT_FOUND,
        "outsider"
    );
    assert_eq!(
        c.remove(&bob, c.s.ws_a, c.s.alice).await,
        StatusCode::FORBIDDEN,
        "member"
    );
    assert_eq!(
        c.remove(&alice, c.s.ws_a, c.s.alice).await,
        StatusCode::BAD_REQUEST,
        "the owner can't leave"
    );
    assert_eq!(
        c.remove(&alice, c.s.ws_a, c.s.carol).await,
        StatusCode::NOT_FOUND,
        "not a member"
    );
    // An admin can remove members but not other admins or the owner.
    sqlx::query("UPDATE memberships SET role = 'admin' WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(
        c.remove(&bob, c.s.ws_a, c.s.alice).await,
        StatusCode::FORBIDDEN
    );
    // Anyone but the owner may leave.
    assert_eq!(
        c.remove(&bob, c.s.ws_a, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    assert!(!c.sees(&bob, c.s.a_general).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn private_channel_members_add_people_from_the_workspace(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_private;
    assert_eq!(
        c.add_to_channel(&bob, ch, c.s.bob).await,
        StatusCode::NOT_FOUND,
        "can't add yourself to what you can't see"
    );
    assert_eq!(
        c.add_to_channel(&alice, ch, c.s.carol).await,
        StatusCode::NOT_FOUND,
        "carol isn't in the workspace"
    );
    assert_eq!(
        c.add_to_channel(&alice, c.s.a_general, c.s.bob).await,
        StatusCode::BAD_REQUEST,
        "public: everyone's in"
    );
    assert_eq!(
        c.add_to_channel(&alice, ch, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.add_to_channel(&alice, ch, c.s.bob).await,
        StatusCode::NO_CONTENT,
        "idempotent"
    );

    let list: ListChannelMembersResponse = c
        .get(&bob, &format!("/v1/channels/{ch}/members"))
        .await
        .json()
        .await
        .unwrap();
    let names: Vec<_> = list.members.iter().map(|u| u.username.as_str()).collect();
    assert_eq!(names, ["alice", "bob"]);

    assert_eq!(
        c.remove_from_channel(&bob, ch, c.s.alice).await,
        StatusCode::FORBIDDEN,
        "members can't remove others"
    );
    assert_eq!(
        c.remove_from_channel(&bob, ch, c.s.bob).await,
        StatusCode::NO_CONTENT,
        "but can leave"
    );
    assert!(!c.sees(&bob, ch).await);
    assert_eq!(
        c.add_to_channel(&alice, ch, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.remove_from_channel(&alice, ch, c.s.bob).await,
        StatusCode::NO_CONTENT,
        "the owner can remove"
    );
    assert!(!c.sees(&bob, ch).await);
}
