//! Moderation (M1 slice 9): bans keep someone out even with a join link, and a
//! workspace's owner and admins can see what moderators did.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId, UserId, WorkspaceId};
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, CreateInviteResponse, ListBansResponse, ListWorkspacesResponse,
    MessageDto,
};

impl Ctx {
    async fn ban(&self, token: &str, ws: WorkspaceId, user: UserId, reason: &str) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/workspaces/{ws}/bans/{user}")))
            .bearer_auth(token)
            .json(&json!({ "reason": reason }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn unban(&self, token: &str, ws: WorkspaceId, user: UserId) -> StatusCode {
        self.http
            .delete(self.url(&format!("/v1/workspaces/{ws}/bans/{user}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn link(&self, token: &str, ws: WorkspaceId) -> String {
        let r = self
            .post_json(
                token,
                &format!("/v1/workspaces/{ws}/invites"),
                &json!({"max_uses": 10}),
            )
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<CreateInviteResponse>().await.unwrap().code
    }

    async fn join(&self, token: &str, code: &str) -> StatusCode {
        self.post_json(token, "/v1/invites/join", &json!({ "code": code }))
            .await
            .status()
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

    async fn audit(&self, token: &str, ws: WorkspaceId) -> reqwest::Response {
        self.get(token, &format!("/v1/workspaces/{ws}/audit")).await
    }

    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": text});
        let r = self
            .post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await;
        r.json().await.unwrap()
    }

    async fn set_role(&self, token: &str, ws: WorkspaceId, user: UserId, role: &str) {
        let r = self
            .http
            .put(self.url(&format!("/v1/workspaces/{ws}/members/{user}/role")))
            .bearer_auth(token)
            .json(&json!({ "role": role }))
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success());
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_banned_person_is_removed_and_kept_out_until_unbanned(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let code = c.link(&alice, ws).await;
    assert_eq!(
        c.ban(&alice, ws, c.s.bob, "spam").await,
        StatusCode::NO_CONTENT
    );
    assert!(!c.in_workspace(&bob, ws).await, "removed at once");
    assert_ne!(
        c.join(&bob, &code).await,
        StatusCode::OK,
        "a link doesn't get them back"
    );

    let bans: ListBansResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/bans"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(bans.bans.len(), 1);
    assert_eq!(bans.bans[0].user.id, c.s.bob);
    assert_eq!(bans.bans[0].reason, "spam");
    assert_eq!(
        bans.bans[0].banned_by.as_ref().map(|u| u.id),
        Some(c.s.alice)
    );

    assert_eq!(c.unban(&alice, ws, c.s.bob).await, StatusCode::NO_CONTENT);
    assert_eq!(c.join(&bob, &code).await, StatusCode::OK, "welcome back");
    assert!(c.in_workspace(&bob, ws).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn bans_follow_the_same_rules_as_removing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = c.s.ws_a;
    assert_eq!(
        c.ban(&bob, ws, c.s.alice, "").await,
        StatusCode::FORBIDDEN,
        "a member can't"
    );
    assert_eq!(
        c.ban(&carol, ws, c.s.bob, "").await,
        StatusCode::NOT_FOUND,
        "outsiders see nothing"
    );
    assert_eq!(
        c.ban(&alice, ws, c.s.alice, "").await,
        StatusCode::BAD_REQUEST,
        "not yourself"
    );
    c.set_role(&alice, ws, c.s.bob, "admin").await;
    assert_eq!(
        c.ban(&bob, ws, c.s.alice, "").await,
        StatusCode::FORBIDDEN,
        "nor the owner"
    );
    let long = "x".repeat(201);
    assert_eq!(
        c.ban(&alice, ws, c.s.bob, &long).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.ban(&alice, ws, c.s.carol, "").await,
        StatusCode::NOT_FOUND,
        "someone who was never here looks the same as no one"
    );
    // Someone who spoke here and left can still be banned, so they can't come back.
    let code = c.link(&alice, ws).await;
    assert_eq!(c.join(&carol, &code).await, StatusCode::OK);
    let body = json!({"client_message_id": ClientMessageId::new(), "body": "bye all"});
    let path = format!("/v1/channels/{}/messages", c.s.a_general);
    assert_eq!(
        c.post_json(&carol, &path, &body).await.status(),
        StatusCode::CREATED
    );
    let leave = c
        .http
        .delete(c.url(&format!("/v1/workspaces/{ws}/members/{}", c.s.carol)))
        .bearer_auth(&carol)
        .send()
        .await
        .unwrap();
    assert_eq!(leave.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        c.ban(&alice, ws, c.s.carol, "").await,
        StatusCode::NO_CONTENT
    );
    let code = c.link(&alice, ws).await;
    assert_ne!(c.join(&carol, &code).await, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn moderators_see_what_moderators_did(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let theirs = c.say(&bob, ch, "something rude").await;
    let mine = c.say(&alice, ch, "my own typo").await;
    let delete = |id| {
        c.http
            .delete(c.url(&format!("/v1/channels/{ch}/messages/{id}")))
            .bearer_auth(&alice)
            .send()
    };
    assert!(delete(theirs.id).await.unwrap().status().is_success());
    assert!(delete(mine.id).await.unwrap().status().is_success());
    c.set_role(&alice, ws, c.s.bob, "admin").await;
    let _ = c.link(&bob, ws).await;
    c.set_role(&alice, ws, c.s.bob, "member").await;

    assert_eq!(
        c.audit(&bob, ws).await.status(),
        StatusCode::FORBIDDEN,
        "members can't read it"
    );
    assert_eq!(c.audit(&carol, ws).await.status(), StatusCode::NOT_FOUND);

    c.ban(&alice, ws, c.s.bob, "rude").await;
    c.unban(&alice, ws, c.s.bob).await;
    let log: AuditLogResponse = c.audit(&alice, ws).await.json().await.unwrap();
    let seen: Vec<(AuditAction, Option<UserId>, Option<UserId>, &str)> = log
        .entries
        .iter()
        .map(|e| {
            (
                e.action,
                e.actor.as_ref().map(|u| u.id),
                e.target.as_ref().map(|u| u.id),
                e.detail.as_str(),
            )
        })
        .collect();
    let (a, b) = (Some(c.s.alice), Some(c.s.bob));
    assert_eq!(
        seen,
        vec![
            (AuditAction::MemberUnbanned, a, b, ""),
            (AuditAction::MemberBanned, a, b, "rude"),
            (AuditAction::InviteRevoked, a, b, "demoted"),
            (AuditAction::RoleChanged, a, b, "member"),
            (AuditAction::InviteCreated, b, None, ""),
            (AuditAction::RoleChanged, a, b, "admin"),
            (AuditAction::MessageDeleted, a, b, "#general"),
        ],
        "newest first; deleting your own message isn't moderation"
    );
    let json = serde_json::to_string(&log).unwrap();
    assert!(
        !json.contains("something rude"),
        "the deleted text is never kept"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn each_join_link_shows_who_made_it(pool: PgPool) {
    use yapp_protocol::http::ListInvitesResponse;
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    c.set_role(&alice, ws, c.s.bob, "admin").await;
    c.link(&bob, ws).await;
    let list: ListInvitesResponse = c
        .get(&alice, &format!("/v1/workspaces/{ws}/invites"))
        .await
        .json()
        .await
        .unwrap();
    let makers: Vec<Option<UserId>> = list
        .invites
        .iter()
        .map(|i| i.created_by.as_ref().map(|u| u.id))
        .collect();
    assert_eq!(makers, vec![Some(c.s.bob)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn server_admins_see_who_hits_rate_limits(pool: PgPool) {
    use std::time::Duration;
    use yapp_protocol::http::{RateLimitHitsResponse, RateLimitKind};
    use yapp_server::app::Config;
    let config = Config {
        sends_per_user: (1, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let name = yapp_domain::Username::parse("alice").unwrap();
    assert!(
        yapp_server::invites::set_instance_admin(&c.pool, &name, true)
            .await
            .unwrap()
    );
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let path = format!("/v1/channels/{}/messages", c.s.a_general);
    for expected in [
        StatusCode::CREATED,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::TOO_MANY_REQUESTS,
    ] {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": "hi"});
        assert_eq!(c.post_json(&bob, &path, &body).await.status(), expected);
    }

    let path = "/v1/admin/rate-limits";
    assert_eq!(c.get(&bob, path).await.status(), StatusCode::FORBIDDEN);
    let hits: RateLimitHitsResponse = c.get(&alice, path).await.json().await.unwrap();
    assert_eq!(hits.hits.len(), 1, "repeats within a minute are one entry");
    let hit = &hits.hits[0];
    assert_eq!(hit.user.id, c.s.bob);
    assert_eq!(hit.limit, RateLimitKind::Messages);
    assert_eq!(hit.count, 2);
}
