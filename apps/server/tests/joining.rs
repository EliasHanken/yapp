//! Joining a workspace with an invite link, as an existing account (M1 slice 4c).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws, error_code};
use yapp_domain::WorkspaceId;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    CreateInviteResponse, JoinWorkspaceResponse, ListInvitesResponse, ListWorkspacesResponse,
};

impl Ctx {
    async fn workspace_invite(&self, token: &str, ws: WorkspaceId) -> reqwest::Response {
        let body = json!({ "max_uses": 2 });
        self.post_json(token, &format!("/v1/workspaces/{ws}/invites"), &body)
            .await
    }

    async fn join(&self, token: &str, code: &str) -> reqwest::Response {
        self.post_json(token, "/v1/invites/join", &json!({ "code": code }))
            .await
    }

    async fn in_workspace(&self, token: &str, ws: WorkspaceId) -> bool {
        let l: ListWorkspacesResponse = self
            .get(token, "/v1/workspaces")
            .await
            .json()
            .await
            .unwrap();
        l.workspaces.iter().any(|w| w.id == ws)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_owner_invites_an_existing_account_which_joins_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (carol, bob) = (c.login("carol").await, c.login("bob").await);
    // carol owns workspace B; bob isn't in it.
    let r = c.workspace_invite(&carol, c.s.ws_b).await;
    assert_eq!(r.status(), StatusCode::OK);
    let invite: CreateInviteResponse = r.json().await.unwrap();
    assert!(!invite.invite.creates_accounts);

    let r = c.join(&bob, &invite.code).await;
    assert_eq!(r.status(), StatusCode::OK);
    let joined: JoinWorkspaceResponse = r.json().await.unwrap();
    assert_eq!(joined.workspace_id, c.s.ws_b);
    assert!(c.in_workspace(&bob, c.s.ws_b).await);
    // Joining again changes nothing and uses nothing up.
    assert_eq!(c.join(&bob, &invite.code).await.status(), StatusCode::OK);
    let list: ListInvitesResponse = c
        .get(&carol, &format!("/v1/workspaces/{}/invites", c.s.ws_b))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(list.invites[0].uses, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn workspace_links_never_create_accounts(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let carol = c.login("carol").await;
    let invite: CreateInviteResponse = c
        .workspace_invite(&carol, c.s.ws_b)
        .await
        .json()
        .await
        .unwrap();
    let r = c
        .http
        .post(c.url("/v1/accounts"))
        .json(&json!({
            "invite": invite.code, "username": "mallory",
            "display_name": "M", "password": "correct horse battery staple"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_invite");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_owners_and_admins_invite_and_bad_codes_all_look_alike(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    assert_eq!(
        c.workspace_invite(&bob, c.s.ws_a).await.status(),
        StatusCode::FORBIDDEN,
        "member"
    );
    assert_eq!(
        c.workspace_invite(&carol, c.s.ws_a).await.status(),
        StatusCode::NOT_FOUND,
        "outsider"
    );
    let r = c
        .get(&bob, &format!("/v1/workspaces/{}/invites", c.s.ws_a))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    let invite: CreateInviteResponse = c
        .workspace_invite(&alice, c.s.ws_a)
        .await
        .json()
        .await
        .unwrap();
    let path = format!("/v1/workspaces/{}/invites/{}", c.s.ws_a, invite.invite.id);
    let revoked = c
        .http
        .delete(c.url(&path))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::NO_CONTENT);
    for code in [invite.code.as_str(), "yapp_i_nonsense"] {
        let r = c.join(&carol, code).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(error_code(r).await, "invalid_invite");
    }
    assert!(!c.in_workspace(&carol, c.s.ws_a).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_admins_links_stop_working_when_they_lose_the_role(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let make_admin = || async {
        let path = format!("/v1/workspaces/{}/members/{}/role", c.s.ws_a, c.s.bob);
        let r = c
            .http
            .put(c.url(&path))
            .bearer_auth(&alice)
            .json(&json!({"role": "admin"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    };
    let bobs_link = || async {
        let r: CreateInviteResponse = c
            .workspace_invite(&bob, c.s.ws_a)
            .await
            .json()
            .await
            .unwrap();
        r.code
    };

    // Demoted: bob's link dies.
    make_admin().await;
    let link = bobs_link().await;
    let path = format!("/v1/workspaces/{}/members/{}/role", c.s.ws_a, c.s.bob);
    let r = c
        .http
        .put(c.url(&path))
        .bearer_auth(&alice)
        .json(&json!({"role": "member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        c.join(&carol, &link).await.status(),
        StatusCode::BAD_REQUEST
    );

    // Removed: likewise.
    make_admin().await;
    let link = bobs_link().await;
    let path = format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob);
    let r = c
        .http
        .delete(c.url(&path))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        c.join(&carol, &link).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert!(!c.in_workspace(&carol, c.s.ws_a).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_link_works_only_while_its_maker_may_invite(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (bob, carol) = (c.login("bob").await, c.login("carol").await);
    sqlx::query("UPDATE memberships SET role = 'admin' WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let invite: CreateInviteResponse = c
        .workspace_invite(&bob, c.s.ws_a)
        .await
        .json()
        .await
        .unwrap();
    // Demoted without the revocation step (as a race with link creation could leave it):
    // the link must still refuse.
    sqlx::query("UPDATE memberships SET role = 'member' WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.join(&carol, &invite.code).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_invite");
}

/// `ws` is told to ask again who is where.
async fn told(ws: &mut Ws) {
    support::next_matching(ws, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn the_people_there_hear_that_someone_came_or_went_and_nobody_else(pool: PgPool) {
    const HEARS: &[&str] = &["resume.v1", "directory.v1"];
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let member = |user| format!("/v1/workspaces/{}/members/{user}", c.s.ws_b);
    let gone = async |token: &str, path: String| {
        let asked = c.http.delete(c.url(&path)).bearer_auth(token).send().await;
        assert_eq!(asked.unwrap().status(), StatusCode::NO_CONTENT);
    };
    let invite = c.workspace_invite(&carol, c.s.ws_b).await;
    let code = invite.json::<CreateInviteResponse>().await.unwrap().code;
    let mut carols = c.gateway_with(&carol, HEARS).await;
    let mut alices = c.gateway_with(&alice, HEARS).await;

    assert_eq!(c.join(&bob, &code).await.status(), StatusCode::OK);
    told(&mut carols).await;
    gone(&bob, member(c.s.bob)).await;
    told(&mut carols).await;
    assert_eq!(c.join(&bob, &code).await.status(), StatusCode::OK);
    told(&mut carols).await;
    gone(&carol, member(c.s.bob)).await;
    told(&mut carols).await;
    sqlx::query("UPDATE invites SET max_uses = 9")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.join(&bob, &code).await.status(), StatusCode::OK);
    told(&mut carols).await;
    let ban = c
        .http
        .put(c.url(&format!("/v1/workspaces/{}/bans/{}", c.s.ws_b, c.s.bob)))
        .bearer_auth(&carol)
        .json(&json!({ "reason": "" }))
        .send();
    assert_eq!(ban.await.unwrap().status(), StatusCode::NO_CONTENT);
    told(&mut carols).await;

    // Alice, who isn't there, hears nothing: the next thing said to her is her own.
    let quiet = tokio::time::timeout(std::time::Duration::from_millis(300), told(&mut alices));
    assert!(quiet.await.is_err(), "nothing of it reaches her");
}
