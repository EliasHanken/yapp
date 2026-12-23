//! The moderator role (beta slice 5a, docs/plans/2026-12-17-beta-slice5.md): only admins
//! and the owner make one; a moderator deletes members' messages, removes and bans members and
//! reads the audit log, never acting on another moderator, an admin or the owner, and
//! manages nothing; every action is audited.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, PW};
use yapp_domain::{ChannelId, ClientMessageId, MessageId, Role, UserId, WorkspaceId};
use yapp_protocol::http::{AuditAction, AuditLogResponse, ListMembersResponse, MessageDto};
use yapp_server::auth::hash_password;
use yapp_server::testing::{add_member, insert_user};

/// `ws_a` with one person in each role: alice owns it, erin is an admin, dave and mia
/// are moderators, bob is a member. Tokens in that order.
struct Staff {
    alice: String,
    erin: String,
    dave: String,
    mia: String,
    bob: String,
    ids: Ids,
}

struct Ids {
    erin: UserId,
    dave: UserId,
    mia: UserId,
}

impl Ctx {
    async fn person(&self, name: &str) -> UserId {
        let id = insert_user(&self.pool, name, &hash_password(PW).unwrap()).await;
        add_member(&self.pool, self.s.ws_a, id, "member").await;
        id
    }

    async fn set_role(&self, token: &str, ws: WorkspaceId, user: UserId, role: &str) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/workspaces/{ws}/members/{user}/role")))
            .bearer_auth(token)
            .json(&json!({ "role": role }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn staff(&self) -> Staff {
        let (erin, dave, mia) = (
            self.person("erin").await,
            self.person("dave").await,
            self.person("mia").await,
        );
        let alice = self.login("alice").await;
        let ws = self.s.ws_a;
        assert_eq!(
            self.set_role(&alice, ws, erin, "admin").await,
            StatusCode::NO_CONTENT
        );
        for m in [dave, mia] {
            assert_eq!(
                self.set_role(&alice, ws, m, "moderator").await,
                StatusCode::NO_CONTENT
            );
        }
        Staff {
            alice,
            erin: self.login("erin").await,
            dave: self.login("dave").await,
            mia: self.login("mia").await,
            bob: self.login("bob").await,
            ids: Ids { erin, dave, mia },
        }
    }

    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn delete_message(&self, token: &str, ch: ChannelId, m: MessageId) -> StatusCode {
        self.http
            .delete(self.url(&format!("/v1/channels/{ch}/messages/{m}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn ban_status(&self, token: &str, ws: WorkspaceId, user: UserId) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/workspaces/{ws}/bans/{user}")))
            .bearer_auth(token)
            .json(&json!({ "reason": "spam" }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn remove_status(&self, token: &str, ws: WorkspaceId, user: UserId) -> StatusCode {
        self.http
            .delete(self.url(&format!("/v1/workspaces/{ws}/members/{user}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn audit(&self, token: &str, ws: WorkspaceId, query: &str) -> reqwest::Response {
        self.get(token, &format!("/v1/workspaces/{ws}/audit{query}"))
            .await
    }
}

/// A role change and its audit entry are one: if the entry can't be written, the role
/// didn't change and the links its holder made still work.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_never_changes_without_its_audit_entry(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let staff = c.staff().await;
    let ws = c.s.ws_a;
    let r = c
        .post_json(
            &staff.erin,
            &format!("/v1/workspaces/{ws}/invites"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    // The last thing written: the links' entry.
    sqlx::query(
        "ALTER TABLE audit_log ADD CONSTRAINT no_revokes CHECK (action <> 'invite_revoked')",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    assert_eq!(
        c.set_role(&staff.alice, ws, staff.ids.erin, "member").await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let (role, live): (String, i64) = sqlx::query_as(
        "SELECT role, (SELECT count(*) FROM invites WHERE created_by = $2 AND revoked_at IS NULL) \
         FROM memberships WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws.as_uuid())
    .bind(staff.ids.erin.as_uuid())
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!((role.as_str(), live), ("admin", 1));
    let entries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'role_changed' AND detail = 'member'",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(entries, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_admins_and_the_owner_make_moderators(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let staff = c.staff().await;
    let ws = c.s.ws_a;
    let bob = c.s.bob;
    for token in [&staff.dave, &staff.bob] {
        assert_eq!(
            c.set_role(token, ws, bob, "moderator").await,
            StatusCode::FORBIDDEN
        );
    }
    // A moderator can't promote themselves or anyone else to anything.
    assert_eq!(
        c.set_role(&staff.dave, ws, staff.ids.dave, "admin").await,
        StatusCode::FORBIDDEN
    );
    let members: ListMembersResponse = c
        .get(&staff.alice, &format!("/v1/workspaces/{ws}/members"))
        .await
        .json()
        .await
        .unwrap();
    let role_of = |id: UserId| {
        members
            .members
            .iter()
            .find(|m| m.user.id == id)
            .unwrap()
            .role
    };
    assert_eq!(
        role_of(staff.ids.dave),
        Role::Moderator,
        "on the wire for every app"
    );
    assert_eq!(role_of(bob), Role::Member);
    // Promoting is audited, with the role.
    let log: AuditLogResponse = c.audit(&staff.alice, ws, "").await.json().await.unwrap();
    let promoted = log
        .entries
        .iter()
        .filter(|e| e.action == AuditAction::RoleChanged && e.detail == "moderator")
        .count();
    assert_eq!(promoted, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_moderator_can_do_exactly_this_and_no_more(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let staff = c.staff().await;
    let (ws, general) = (c.s.ws_a, c.s.a_general);
    // Deleting a member's message, and reading the audit log: yes.
    let m = c.say(&staff.bob, general, "spam spam").await;
    assert!(
        c.delete_message(&staff.dave, general, m.id)
            .await
            .is_success()
    );
    assert_eq!(c.audit(&staff.dave, ws, "").await.status(), StatusCode::OK);
    // Managing: no. Channels, join links, emoji, roles.
    let r = c
        .post_json(
            &staff.dave,
            &format!("/v1/workspaces/{ws}/channels"),
            &json!({ "name": "mods", "kind": "public" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "a channel");
    let r = c
        .post_json(
            &staff.dave,
            &format!("/v1/workspaces/{ws}/invites"),
            &json!({ "max_uses": 5 }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "a join link");
    // Removing and banning a member: yes.
    let bob = c.s.bob;
    assert_eq!(
        c.remove_status(&staff.dave, ws, bob).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.ban_status(&staff.dave, ws, bob).await,
        StatusCode::NO_CONTENT
    );
    // Listing bans: yes. Lifting one: no, that's for admins and the owner.
    let bans = c
        .get(&staff.dave, &format!("/v1/workspaces/{ws}/bans"))
        .await;
    assert_eq!(bans.status(), StatusCode::OK);
    let unban = |token: String| {
        let c = &c;
        async move {
            c.http
                .delete(c.url(&format!("/v1/workspaces/{ws}/bans/{bob}")))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(unban(staff.dave.clone()).await, StatusCode::FORBIDDEN);
    assert_eq!(unban(staff.erin.clone()).await, StatusCode::NO_CONTENT);
    // A member: none of it.
    c.person("nia").await;
    let nia = c.login("nia").await;
    let m = c.say(&staff.mia, general, "hello").await;
    assert_eq!(
        c.delete_message(&nia, general, m.id).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(c.audit(&nia, ws, "").await.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        c.ban_status(&nia, ws, staff.ids.mia).await,
        StatusCode::FORBIDDEN
    );
    // Someone outside the workspace: not found.
    let carol = c.login("carol").await;
    assert_eq!(
        c.audit(&carol, ws, "").await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_moderator_cannot_act_on_a_moderator_or_above(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let staff = c.staff().await;
    let (ws, general) = (c.s.ws_a, c.s.a_general);
    let above = [
        (staff.ids.mia, &staff.mia),
        (staff.ids.erin, &staff.erin),
        (c.s.alice, &staff.alice),
    ];
    for (id, token) in above {
        let m = c.say(token, general, "mine").await;
        assert_eq!(
            c.delete_message(&staff.dave, general, m.id).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            c.remove_status(&staff.dave, ws, id).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            c.ban_status(&staff.dave, ws, id).await,
            StatusCode::FORBIDDEN
        );
    }
    // Admins outrank moderators, not the owner or each other: deleting included.
    let owners = c.say(&staff.alice, general, "the owner's").await;
    assert_eq!(
        c.delete_message(&staff.erin, general, owners.id).await,
        StatusCode::FORBIDDEN
    );
    let mods = c.say(&staff.mia, general, "a moderator's").await;
    assert!(
        c.delete_message(&staff.erin, general, mods.id)
            .await
            .is_success()
    );
    // An admin may act on a moderator.
    assert_eq!(
        c.remove_status(&staff.erin, ws, staff.ids.mia).await,
        StatusCode::NO_CONTENT
    );
    // Nothing above was done, so nothing above was audited as done by dave.
    let log: AuditLogResponse = c.audit(&staff.alice, ws, "").await.json().await.unwrap();
    assert!(
        log.entries
            .iter()
            .all(|e| e.actor.as_ref().map(|a| a.id) != Some(staff.ids.dave)),
        "{:?}",
        log.entries
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_former_admin_made_moderator_loses_their_join_links(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let staff = c.staff().await;
    let ws = c.s.ws_a;
    let r = c
        .post_json(
            &staff.erin,
            &format!("/v1/workspaces/{ws}/invites"),
            &json!({ "max_uses": 5 }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let code = r
        .json::<yapp_protocol::http::CreateInviteResponse>()
        .await
        .unwrap()
        .code;
    assert_eq!(
        c.set_role(&staff.alice, ws, staff.ids.erin, "moderator")
            .await,
        StatusCode::NO_CONTENT
    );
    // Someone new can't use erin's link any more: moderators don't invite.
    insert_user(&c.pool, "zed", &hash_password(PW).unwrap()).await;
    let zed = c.login("zed").await;
    let r = c
        .post_json(&zed, "/v1/invites/join", &json!({ "code": code }))
        .await;
    assert_ne!(r.status(), StatusCode::OK);
}
