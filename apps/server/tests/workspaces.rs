//! Workspaces, channels and roles from the API (M1 slice 4).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{ChannelKind, Role, WorkspaceId};
use yapp_protocol::http::{
    CreateChannelResponse, CreateWorkspaceResponse, ListMembersResponse, ListWorkspacesResponse,
};

impl Ctx {
    async fn workspaces(&self, token: &str) -> ListWorkspacesResponse {
        self.get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap()
    }

    async fn new_channel(&self, token: &str, ws: WorkspaceId, body: Value) -> reqwest::Response {
        self.post_json(token, &format!("/v1/workspaces/{ws}/channels"), &body)
            .await
    }

    async fn set_role(&self, token: &str, ws: WorkspaceId, user: &str, role: &str) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/workspaces/{ws}/members/{user}/role")))
            .bearer_auth(token)
            .json(&json!({ "role": role }))
            .send()
            .await
            .unwrap()
            .status()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn anyone_can_create_a_workspace_and_owns_it_with_a_general_channel(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let r = c
        .post_json(&bob, "/v1/workspaces", &json!({"name": " Board Games "}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let created: CreateWorkspaceResponse = r.json().await.unwrap();
    let ws = created.workspace;
    assert_eq!((ws.name.as_str(), ws.role), ("Board Games", Role::Owner));
    assert_eq!(ws.channels.len(), 1);
    assert_eq!(ws.channels[0].name, "general");
    assert!(
        c.workspaces(&bob)
            .await
            .workspaces
            .iter()
            .any(|w| w.id == ws.id)
    );

    let r = c
        .post_json(&bob, "/v1/workspaces", &json!({"name": "  "}))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn owners_create_channels_members_may_not_and_outsiders_see_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = c.s.ws_a;

    let r = c
        .new_channel(&alice, ws, json!({"name": "Game Night", "kind": "public"}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let made: CreateChannelResponse = r.json().await.unwrap();
    assert_eq!(made.channel.name, "game-night");
    let bob_sees = c.workspaces(&bob).await;
    assert!(
        bob_sees.workspaces[0]
            .channels
            .iter()
            .any(|ch| ch.id == made.channel.id)
    );

    let r = c
        .new_channel(&alice, ws, json!({"name": "game night", "kind": "public"}))
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "name_taken");
    let r = c
        .new_channel(&alice, ws, json!({"name": "what?", "kind": "public"}))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    let r = c
        .new_channel(&bob, ws, json!({"name": "mine", "kind": "public"}))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c
        .new_channel(&carol, ws, json!({"name": "mine", "kind": "public"}))
        .await;
    assert_eq!(
        r.status(),
        StatusCode::NOT_FOUND,
        "not a member: no hint it exists"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_channel_starts_with_only_its_creator(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .new_channel(
            &alice,
            c.s.ws_a,
            json!({"name": "plans", "kind": "private"}),
        )
        .await;
    let made: CreateChannelResponse = r.json().await.unwrap();
    assert_eq!(made.channel.kind, ChannelKind::Private);
    let has = |l: &ListWorkspacesResponse| {
        l.workspaces[0]
            .channels
            .iter()
            .any(|ch| ch.id == made.channel.id)
    };
    assert!(has(&c.workspaces(&alice).await));
    assert!(!has(&c.workspaces(&bob).await));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_owner_makes_admins_who_manage_channels_but_not_roles(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = c.s.ws_a;
    let (bob_id, alice_id, carol_id) = (
        c.s.bob.to_string(),
        c.s.alice.to_string(),
        c.s.carol.to_string(),
    );

    assert_eq!(
        c.set_role(&bob, ws, &bob_id, "admin").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.set_role(&alice, ws, &bob_id, "admin").await,
        StatusCode::NO_CONTENT
    );
    let r = c
        .new_channel(&bob, ws, json!({"name": "admins-can", "kind": "public"}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.workspaces(&bob).await.workspaces[0].role, Role::Admin);

    assert_eq!(
        c.set_role(&bob, ws, &alice_id, "member").await,
        StatusCode::FORBIDDEN,
        "admins don't set roles"
    );
    assert_eq!(
        c.set_role(&alice, ws, &alice_id, "member").await,
        StatusCode::BAD_REQUEST,
        "the owner stays owner"
    );
    assert_eq!(
        c.set_role(&alice, ws, &bob_id, "owner").await,
        StatusCode::BAD_REQUEST,
        "no second owner"
    );
    assert_eq!(
        c.set_role(&alice, ws, &carol_id, "admin").await,
        StatusCode::NOT_FOUND,
        "not a member"
    );

    let members: ListMembersResponse = c
        .get(&bob, &format!("/v1/workspaces/{ws}/members"))
        .await
        .json()
        .await
        .unwrap();
    let roles: Vec<(&str, Role)> = members
        .members
        .iter()
        .map(|m| (m.user.username.as_str(), m.role))
        .collect();
    assert_eq!(roles, vec![("alice", Role::Owner), ("bob", Role::Admin)]);
    let r = c.get(&carol, &format!("/v1/workspaces/{ws}/members")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}
