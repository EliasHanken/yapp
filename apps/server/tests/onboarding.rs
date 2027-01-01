//! Beta slice 4: workspace sign-up links and landing channels. A workspace owner may make
//! a link that creates accounts only while the operator allows them (`--workspace-sign-up`),
//! an instance admin has allowed that workspace (`yapp-server admin allow-sign-up`), and
//! they're still owner. An invite may name a landing channel, a public channel of its
//! workspace, which reaches only apps that ask (`onboarding.v1`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, CreateInviteResponse, CreateWorkspaceResponse,
    JoinWorkspaceResponse, ListInvitesResponse, ListWorkspacesResponse, LoginResponse,
};
use yapp_protocol::version::{FEATURES_HEADER, ONBOARDING};
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::invites;
use yapp_server::testing::server_pool;

const NEW_PW: &str = "dana's long password";

fn allowing() -> Config {
    Config {
        workspace_sign_up: true,
        ..Config::default()
    }
}

/// alice owns workspace A (bob is a member); carol owns B. Sign-up links allowed, and
/// workspace A allowed to make them.
async fn ctx(pool: PgPool) -> Ctx {
    with_config(pool, allowing()).await
}

async fn with_config(pool: PgPool, config: Config) -> Ctx {
    let c = Ctx::with_config(pool, config).await;
    c.allow(c.s.ws_a, true).await;
    c
}

impl Ctx {
    /// What `yapp-server admin allow-sign-up` does.
    async fn allow(&self, ws: WorkspaceId, allowed: bool) {
        assert!(
            invites::set_sign_up_allowed(&self.pool, ws, allowed)
                .await
                .unwrap()
        );
    }

    /// `POST /v1/workspaces/{ws}/invites` with `body`, as an app with `onboarding.v1`.
    async fn link(&self, token: &str, ws: WorkspaceId, body: Value) -> reqwest::Response {
        self.link_as(token, ws, body, true).await
    }

    async fn link_as(
        &self,
        token: &str,
        ws: WorkspaceId,
        body: Value,
        onboarding: bool,
    ) -> reqwest::Response {
        let mut req = self
            .http
            .post(self.url(&format!("/v1/workspaces/{ws}/invites")))
            .bearer_auth(token)
            .json(&body);
        if onboarding {
            req = req.header(FEATURES_HEADER, ONBOARDING);
        }
        req.send().await.unwrap()
    }

    async fn sign_up_link(
        &self,
        token: &str,
        ws: WorkspaceId,
        extra: Value,
    ) -> CreateInviteResponse {
        let mut body = json!({ "creates_accounts": true, "max_uses": 5 });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let r = self.link(token, ws, body).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn sign_up(&self, code: &str, username: &str, onboarding: bool) -> reqwest::Response {
        let mut req = self.http.post(self.url("/v1/accounts")).json(&json!({
            "invite": code,
            "username": username,
            "display_name": "Dana Doe",
            "password": NEW_PW,
        }));
        if onboarding {
            req = req.header(FEATURES_HEADER, ONBOARDING);
        }
        req.send().await.unwrap()
    }

    async fn join_as(&self, token: &str, code: &str, onboarding: bool) -> reqwest::Response {
        let mut req = self
            .http
            .post(self.url("/v1/invites/join"))
            .bearer_auth(token)
            .json(&json!({ "code": code }));
        if onboarding {
            req = req.header(FEATURES_HEADER, ONBOARDING);
        }
        req.send().await.unwrap()
    }

    async fn users(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM users")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn set_role(&self, ws: WorkspaceId, user: yapp_domain::UserId, role: &str) {
        sqlx::query("UPDATE memberships SET role = $3 WHERE workspace_id = $1 AND user_id = $2")
            .bind(ws.as_uuid())
            .bind(user.as_uuid())
            .bind(role)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_owners_sign_up_link_creates_an_account_in_the_workspace(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c.sign_up_link(&alice, c.s.ws_a, json!({})).await;
    assert!(link.invite.creates_accounts);

    let r = c.sign_up(&link.code, "dana", true).await;
    assert_eq!(r.status(), StatusCode::OK);
    let dana: LoginResponse = r.json().await.unwrap();
    let mine: ListWorkspacesResponse = c
        .get(&dana.token, "/v1/workspaces")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        mine.workspaces.iter().map(|w| w.id).collect::<Vec<_>>(),
        [c.s.ws_a]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_sign_up_link_needs_the_instance_setting(pool: PgPool) {
    // Off: no link is made, even in a workspace an instance admin allowed.
    let off = with_config(pool.clone(), Config::default()).await;
    let alice = off.login("alice").await;
    let r = off
        .link(&alice, off.s.ws_a, json!({ "creates_accounts": true }))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "sign_up_off");

    // Made while on, then the operator turns it off: the link stops at once.
    let on = spawn(
        AppState::with_config(server_pool(&pool), allowing()),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let link: CreateInviteResponse = off
        .http
        .post(format!(
            "http://{}/v1/workspaces/{}/invites",
            on.addr, off.s.ws_a
        ))
        .bearer_auth(&alice)
        .header(FEATURES_HEADER, ONBOARDING)
        .json(&json!({ "creates_accounts": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let before = off.users().await;
    let r = off.sign_up(&link.code, "dana", true).await;
    assert_eq!(error_code(r).await, "invalid_invite");
    assert_eq!(off.users().await, before, "no account");
    // An existing account can't use it to join either.
    let bob_in_b = off.login("carol").await;
    let r = off.join_as(&bob_in_b, &link.code, true).await;
    assert_eq!(error_code(r).await, "invalid_invite");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_owner_makes_sign_up_links(pool: PgPool) {
    let c = ctx(pool).await;
    c.set_role(c.s.ws_a, c.s.bob, "admin").await;
    let bob = c.login("bob").await;
    let r = c
        .link(&bob, c.s.ws_a, json!({ "creates_accounts": true }))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "forbidden");
    // An admin's join link is still fine.
    let r = c.link(&bob, c.s.ws_a, json!({})).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_without_onboarding_never_makes_a_sign_up_link(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    // An older app doesn't send the field; one that sends it without naming the feature
    // isn't heard either.
    let r = c
        .link_as(&alice, c.s.ws_a, json!({ "creates_accounts": true }), false)
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let made: CreateInviteResponse = r.json().await.unwrap();
    assert!(!made.invite.creates_accounts);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sign_up_link_stops_when_its_maker_is_no_longer_owner(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c.sign_up_link(&alice, c.s.ws_a, json!({})).await;
    // Ownership moves to bob; alice stays as an admin.
    c.set_role(c.s.ws_a, c.s.alice, "admin").await;
    c.set_role(c.s.ws_a, c.s.bob, "owner").await;
    let before = c.users().await;
    let r = c.sign_up(&link.code, "dana", true).await;
    assert_eq!(error_code(r).await, "invalid_invite");
    assert_eq!(c.users().await, before);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_used_up_expired_or_revoked_link_creates_nothing(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let used = c
        .sign_up_link(&alice, c.s.ws_a, json!({ "max_uses": 1 }))
        .await;
    assert_eq!(
        c.sign_up(&used.code, "dana", true).await.status(),
        StatusCode::OK
    );
    let expired = c.sign_up_link(&alice, c.s.ws_a, json!({})).await;
    sqlx::query("UPDATE invites SET expires_at = now() - interval '1 second' WHERE id = $1")
        .bind(expired.invite.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let revoked = c.sign_up_link(&alice, c.s.ws_a, json!({})).await;
    let r = c
        .http
        .delete(c.url(&format!(
            "/v1/workspaces/{}/invites/{}",
            c.s.ws_a, revoked.invite.id
        )))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let count = |sql: &'static str| {
        let pool = c.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let before = (
        count("SELECT count(*) FROM users").await,
        count("SELECT count(*) FROM memberships").await,
        count("SELECT count(*) FROM sessions").await,
    );
    for (code, name) in [
        (&used.code, "erin"),
        (&expired.code, "fred"),
        (&revoked.code, "gina"),
    ] {
        let r = c.sign_up(code, name, true).await;
        assert_eq!(error_code(r).await, "invalid_invite", "{name}");
    }
    let after = (
        count("SELECT count(*) FROM users").await,
        count("SELECT count(*) FROM memberships").await,
        count("SELECT count(*) FROM sessions").await,
    );
    assert_eq!(after, before, "no user, membership or session");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_landing_channel_must_be_public_and_in_the_workspace(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    for channel in [c.s.a_private, c.s.b_general, ChannelId::new()] {
        let r = c
            .link(&alice, c.s.ws_a, json!({ "landing_channel_id": channel }))
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{channel}");
        assert_eq!(error_code(r).await, "invalid_request");
    }
    let r = c
        .link(
            &alice,
            c.s.ws_a,
            json!({ "landing_channel_id": c.s.a_general }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let made: CreateInviteResponse = r.json().await.unwrap();
    assert_eq!(made.invite.landing_channel_id, Some(c.s.a_general));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_landing_channel_reaches_only_apps_that_ask(pool: PgPool) {
    let c = ctx(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let link = c
        .sign_up_link(
            &alice,
            c.s.ws_a,
            json!({ "landing_channel_id": c.s.a_general }),
        )
        .await;

    let with: LoginResponse = c
        .sign_up(&link.code, "dana", true)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(with.landing_channel_id, Some(c.s.a_general));
    let r = c.sign_up(&link.code, "erin", false).await;
    let raw: Value = r.json().await.unwrap();
    assert!(raw.get("landing_channel_id").is_none(), "{raw}");

    // Joining with an existing account, and the invite lists.
    let joined: JoinWorkspaceResponse = c
        .join_as(&carol, &link.code, true)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(joined.landing_channel_id, Some(c.s.a_general));
    let raw: Value = c
        .get(&alice, &format!("/v1/workspaces/{}/invites", c.s.ws_a))
        .await
        .json()
        .await
        .unwrap();
    assert!(
        raw["invites"][0].get("landing_channel_id").is_none(),
        "{raw}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_landing_channel_falls_back_to_the_default(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let lobby = yapp_server::testing::insert_channel(&c.pool, c.s.ws_a, "lobby", "public").await;
    let link = c
        .sign_up_link(&alice, c.s.ws_a, json!({ "landing_channel_id": lobby }))
        .await;
    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(lobby.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.sign_up(&link.code, "dana", true).await;
    assert_eq!(r.status(), StatusCode::OK, "the invite stays");
    let dana: LoginResponse = r.json().await.unwrap();
    assert_eq!(dana.landing_channel_id, None, "the app opens its default");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_landing_channel_made_private_isnt_landed_in(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c
        .sign_up_link(
            &alice,
            c.s.ws_a,
            json!({ "landing_channel_id": c.s.a_general }),
        )
        .await;
    sqlx::query("UPDATE channels SET kind = 'private' WHERE id = $1")
        .bind(c.s.a_general.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let dana: LoginResponse = c
        .sign_up(&link.code, "dana", true)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(dana.landing_channel_id, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn sign_ups_are_limited_per_address(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            login_attempts_per_ip: (3, Duration::from_secs(60)),
            ..allowing()
        },
    )
    .await;
    for _ in 0..3 {
        let r = c.sign_up("yapp_i_unknown", "dana", true).await;
        assert_eq!(error_code(r).await, "invalid_invite");
    }
    let r = c.sign_up("yapp_i_unknown", "dana", true).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn workspace_sign_ups_are_limited_per_instance_per_hour(pool: PgPool) {
    let c = with_config(
        pool,
        Config {
            workspace_sign_ups_per_hour: 2,
            ..allowing()
        },
    )
    .await;
    c.allow(c.s.ws_b, true).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let a = c
        .sign_up_link(&alice, c.s.ws_a, json!({ "max_uses": 10 }))
        .await;
    let b = c
        .sign_up_link(&carol, c.s.ws_b, json!({ "max_uses": 10 }))
        .await;
    // Failed attempts don't count: a stranger can't use up the hour with bad codes.
    for _ in 0..5 {
        let r = c.sign_up("yapp_i_unknown", "zed", true).await;
        assert_eq!(error_code(r).await, "invalid_invite");
    }
    for (code, name) in [(&a.code, "dana"), (&b.code, "erin")] {
        assert_eq!(c.sign_up(code, name, true).await.status(), StatusCode::OK);
    }
    let before = c.users().await;
    let r = c.sign_up(&a.code, "fred", true).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(c.users().await, before);
}

#[sqlx::test(migrations = "./migrations")]
async fn each_workspace_meets_its_own_ceiling_first(pool: PgPool) {
    let c = with_config(
        pool,
        Config {
            sign_ups_per_workspace_per_hour: 2,
            ..allowing()
        },
    )
    .await;
    c.allow(c.s.ws_b, true).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let a = c
        .sign_up_link(&alice, c.s.ws_a, json!({ "max_uses": 10 }))
        .await;
    for name in ["dana", "erin"] {
        assert_eq!(
            c.sign_up(&a.code, name, true).await.status(),
            StatusCode::OK
        );
    }
    let r = c.sign_up(&a.code, "fred", true).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    // A busy workspace doesn't use up another's hour.
    let b = c.sign_up_link(&carol, c.s.ws_b, json!({})).await;
    assert_eq!(
        c.sign_up(&b.code, "gina", true).await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn instance_invites_dont_share_the_workspace_ceiling(pool: PgPool) {
    let c = with_config(
        pool,
        Config {
            workspace_sign_ups_per_hour: 1,
            ..allowing()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let a = c
        .sign_up_link(&alice, c.s.ws_a, json!({ "max_uses": 10 }))
        .await;
    assert_eq!(
        c.sign_up(&a.code, "dana", true).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        c.sign_up(&a.code, "erin", true).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the workspace links' hour is used up"
    );
    // The operator's own invite still works.
    let new = invites::NewInvite {
        workspace: None,
        creates_accounts: true,
        issued_as: invites::IssuedAs::Instance,
        landing: None,
        max_uses: Some(5),
        expires_in_hours: None,
    };
    let (code, _) = invites::create(&c.pool, None, &new).await.unwrap();
    for name in ["fred", "gina"] {
        assert_eq!(c.sign_up(&code, name, true).await.status(), StatusCode::OK);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_owner_of_a_workspace_they_made_cant_make_sign_up_links(pool: PgPool) {
    // Anyone with an account may make a workspace and own it: owning one is no reason to
    // let them make accounts on this server.
    let c = ctx(pool).await;
    let bob = c.login("bob").await;
    let made: CreateWorkspaceResponse = c
        .post_json(&bob, "/v1/workspaces", &json!({ "name": "Bob's" }))
        .await
        .json()
        .await
        .unwrap();
    let r = c
        .link(&bob, made.workspace.id, json!({ "creates_accounts": true }))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "sign_up_off");
    // A join link is still fine.
    let r = c.link(&bob, made.workspace.id, json!({})).await;
    assert_eq!(r.status(), StatusCode::OK);

    // Once an instance admin allows that workspace, it works.
    c.allow(made.workspace.id, true).await;
    let link = c.sign_up_link(&bob, made.workspace.id, json!({})).await;
    assert_eq!(
        c.sign_up(&link.code, "dana", true).await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn denying_a_workspace_stops_its_live_sign_up_links(pool: PgPool) {
    let c = ctx(pool).await;
    let alice = c.login("alice").await;
    let link = c.sign_up_link(&alice, c.s.ws_a, json!({})).await;
    c.allow(c.s.ws_a, false).await;
    let before = c.users().await;
    let r = c.sign_up(&link.code, "dana", true).await;
    assert_eq!(error_code(r).await, "invalid_invite");
    assert_eq!(c.users().await, before, "no account");
    let carol = c.login("carol").await;
    let r = c.join_as(&carol, &link.code, true).await;
    assert_eq!(error_code(r).await, "invalid_invite", "nor a join");
    // A join link of the same workspace is untouched.
    let join: CreateInviteResponse = c
        .link(&alice, c.s.ws_a, json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        c.join_as(&carol, &join.code, true).await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operator_finds_a_workspace_by_id_or_unique_name(pool: PgPool) {
    let c = ctx(pool).await;
    let id = c.s.ws_a.to_string();
    assert_eq!(
        invites::workspace_for_operator(&c.pool, &id)
            .await
            .unwrap()
            .id,
        c.s.ws_a
    );
    let a_name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
        .bind(c.s.ws_a.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let found = invites::workspace_for_operator(&c.pool, &a_name)
        .await
        .unwrap();
    assert_eq!(
        (found.id, found.owner.as_deref()),
        (c.s.ws_a, Some("alice"))
    );
    // Anyone may make a workspace with the same name: then the name says nothing.
    let bob = c.login("bob").await;
    c.post_json(&bob, "/v1/workspaces", &json!({ "name": a_name }))
        .await;
    let err = invites::workspace_for_operator(&c.pool, &a_name)
        .await
        .unwrap_err();
    assert!(err.contains(&id), "lists the ids to choose from: {err}");
    assert!(
        invites::workspace_for_operator(&c.pool, "nowhere")
            .await
            .is_err()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_former_instance_admins_invites_stay_listed_for_revocation(pool: PgPool) {
    let c = ctx(pool).await;
    for user in [c.s.alice, c.s.carol] {
        sqlx::query("UPDATE users SET instance_admin = true WHERE id = $1")
            .bind(user.as_uuid())
            .execute(&c.pool)
            .await
            .unwrap();
    }
    let alice = c.login("alice").await;
    let made: CreateInviteResponse = c
        .post_json(&alice, "/v1/invites", &json!({}))
        .await
        .json()
        .await
        .unwrap();
    sqlx::query("UPDATE users SET instance_admin = false WHERE id = $1")
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let carol = c.login("carol").await;
    let listed: ListInvitesResponse = c.get(&carol, "/v1/invites").await.json().await.unwrap();
    assert!(listed.invites.iter().any(|i| i.id == made.invite.id));
    let r = c
        .http
        .delete(c.url(&format!("/v1/invites/{}", made.invite.id)))
        .bearer_auth(&carol)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        error_code(c.sign_up(&made.code, "dana", true).await).await,
        "invalid_invite"
    );
}

/// Each of `token`'s workspaces, and whether it says they may make sign-up links there,
/// from the server at `addr`.
async fn sign_up_allowed(
    c: &Ctx,
    addr: std::net::SocketAddr,
    token: &str,
    onboarding: bool,
) -> Vec<(WorkspaceId, bool)> {
    let url = format!("http://{addr}/v1/workspaces");
    let mut req = c.http.get(url).bearer_auth(token);
    if onboarding {
        req = req.header(FEATURES_HEADER, ONBOARDING);
    }
    let raw: Value = req.send().await.unwrap().json().await.unwrap();
    if !onboarding {
        assert!(
            raw["workspaces"]
                .as_array()
                .unwrap()
                .iter()
                .all(|w| w.get("sign_up_allowed").is_none()),
            "{raw}"
        );
    }
    let list: ListWorkspacesResponse = serde_json::from_value(raw).unwrap();
    list.workspaces
        .iter()
        .map(|w| (w.id, w.sign_up_allowed))
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn the_workspace_list_says_where_the_owner_may_make_sign_up_links(pool: PgPool) {
    let c = ctx(pool.clone()).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    assert_eq!(
        sign_up_allowed(&c, c.srv.addr, &alice, true).await,
        [(c.s.ws_a, true)],
        "alice owns A, which is allowed"
    );
    assert_eq!(
        sign_up_allowed(&c, c.srv.addr, &alice, false).await,
        [(c.s.ws_a, false)]
    );
    assert_eq!(
        sign_up_allowed(&c, c.srv.addr, &bob, true).await,
        [(c.s.ws_a, false)],
        "only to the owner"
    );
    assert_eq!(
        sign_up_allowed(&c, c.srv.addr, &carol, true).await,
        [(c.s.ws_b, false)],
        "B isn't allowed"
    );
    let off = spawn(
        AppState::new(server_pool(&pool)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        sign_up_allowed(&c, off.addr, &alice, true).await,
        [(c.s.ws_a, false)],
        "nor while the operator's setting is off"
    );
}

/// Whoever may invite but not make accounts is told whether the owner can: no name with it,
/// and nobody else is told.
#[sqlx::test(migrations = "./migrations")]
async fn who_invites_people_learns_whether_the_owner_may_make_accounts(pool: PgPool) {
    async fn owner_may(c: &Ctx, addr: std::net::SocketAddr, token: &str) -> bool {
        let r = c
            .http
            .get(format!("http://{addr}/v1/workspaces/{}/invites", c.s.ws_a))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let list: ListInvitesResponse = r.json().await.unwrap();
        list.owner_makes_accounts
    }
    let c = ctx(pool.clone()).await;
    let (bob, carol) = (c.login("bob").await, c.login("carol").await);
    let path = format!("/v1/workspaces/{}/invites", c.s.ws_a);
    assert_eq!(
        c.get(&bob, &path).await.status(),
        StatusCode::FORBIDDEN,
        "a member"
    );
    assert_eq!(
        c.get(&carol, &path).await.status(),
        StatusCode::NOT_FOUND,
        "nobody here"
    );
    c.set_role(c.s.ws_a, c.s.bob, "admin").await;
    assert!(owner_may(&c, c.srv.addr, &bob).await);

    let off = spawn(
        AppState::new(server_pool(&pool)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    assert!(
        !owner_may(&c, off.addr, &bob).await,
        "the operator's setting is off"
    );
    c.allow(c.s.ws_a, false).await;
    assert!(
        !owner_may(&c, c.srv.addr, &bob).await,
        "no longer allowed here"
    );
}

impl Ctx {
    async fn runs_the_server(&self, user: UserId, does: bool) {
        sqlx::query("UPDATE users SET instance_admin = $2 WHERE id = $1")
            .bind(user.as_uuid())
            .bind(does)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// A link into workspace A from `token`, who runs the server.
    async fn server_link(&self, token: &str) -> CreateInviteResponse {
        let body = json!({ "workspace_id": self.s.ws_a });
        let r = self.post_json(token, "/v1/invites", &body).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// What `path` of workspace A answers `token`, as it's sent.
    async fn of_a(&self, token: &str, path: &str) -> String {
        let path = format!("/v1/workspaces/{}/{path}", self.s.ws_a);
        let r = self.get(token, &path).await;
        assert_eq!(r.status(), StatusCode::OK, "{path}");
        r.text().await.unwrap()
    }

    async fn revoke_in_a(&self, token: &str, made: &CreateInviteResponse) -> StatusCode {
        let path = format!("/v1/workspaces/{}/invites/{}", self.s.ws_a, made.invite.id);
        let r = self.http.delete(self.url(&path)).bearer_auth(token).send();
        r.await.unwrap().status()
    }

    /// What the log of workspace A tells `token` of its links: each entry's action, who did it
    /// and to whom; newest first.
    async fn links_log(
        &self,
        token: &str,
        filter: &str,
    ) -> Vec<(AuditAction, Option<UserId>, Option<UserId>)> {
        let kinds = "action=invite_created,invite_revoked";
        let log = self.of_a(token, &format!("audit?{kinds}{filter}")).await;
        let log: AuditLogResponse = serde_json::from_str(&log).unwrap();
        let entries = log.entries.into_iter();
        entries
            .map(|e| (e.action, e.actor.map(|u| u.id), e.target.map(|u| u.id)))
            .collect()
    }

    /// Carol is in workspace A too.
    async fn carol_joins_a(&self, alice: &str, carol: &str) {
        let link = self.link(alice, self.s.ws_a, json!({})).await;
        let link: CreateInviteResponse = link.json().await.unwrap();
        let joined = self.join_as(carol, &link.code, true).await;
        assert_eq!(joined.status(), StatusCode::OK);
    }
}

/// Who runs the server is for nobody in a workspace to learn from the links made there (#864).
#[sqlx::test(migrations = "./migrations")]
async fn a_link_of_the_servers_names_its_maker_only_to_them_and_who_runs_it(pool: PgPool) {
    let c = ctx(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.carol_joins_a(&alice, &carol).await;
    c.set_role(c.s.ws_a, c.s.bob, "admin").await;
    c.set_role(c.s.ws_a, c.s.carol, "admin").await;
    c.runs_the_server(c.s.bob, true).await;
    let made = c.server_link(&bob).await;
    let maker = async |token: &str| {
        let list = c.of_a(token, "invites").await;
        let list: ListInvitesResponse = serde_json::from_str(&list).unwrap();
        let link = list.invites.into_iter().find(|i| i.id == made.invite.id);
        link.expect("still listed").created_by.map(|u| u.id)
    };
    let bobs = c.s.bob.to_string();
    for (who, token) in [("the owner", &alice), ("an admin", &carol)] {
        assert_eq!(maker(token).await, None, "{who}");
        assert!(!c.of_a(token, "invites").await.contains(&bobs), "{who}");
    }
    assert_eq!(maker(&bob).await, Some(c.s.bob), "their own");
    c.runs_the_server(c.s.carol, true).await;
    assert_eq!(maker(&carol).await, Some(c.s.bob), "runs the server too");
    c.runs_the_server(c.s.bob, false).await;
    assert_eq!(maker(&bob).await, Some(c.s.bob), "still their own");
    assert_eq!(maker(&alice).await, None, "nor who ran it once");

    // The workspace's own links say who made them, as before.
    let own = c.link(&bob, c.s.ws_a, json!({})).await;
    assert_eq!(own.status(), StatusCode::OK);
    assert!(c.of_a(&alice, "invites").await.contains(&bobs));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_log_doesnt_say_who_made_a_link_of_the_servers(pool: PgPool) {
    use AuditAction::{InviteCreated, InviteRevoked};
    let c = ctx(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.carol_joins_a(&alice, &carol).await;
    c.set_role(c.s.ws_a, c.s.bob, "admin").await;
    c.set_role(c.s.ws_a, c.s.carol, "admin").await;
    c.runs_the_server(c.s.bob, true).await;
    let (made, kept) = (c.server_link(&bob).await, c.server_link(&bob).await);
    assert_eq!(c.revoke_in_a(&alice, &made).await, StatusCode::NO_CONTENT);

    let log = async |token: &str, filter: &str| c.links_log(token, filter).await;
    let (a, b) = (Some(c.s.alice), Some(c.s.bob));
    // Alice's own link, which carol joined with, is the oldest.
    let untold = [
        (InviteRevoked, a, None),
        (InviteCreated, None, None),
        (InviteCreated, None, None),
        (InviteCreated, a, None),
    ];
    let told = [
        (InviteRevoked, a, b),
        (InviteCreated, b, None),
        (InviteCreated, b, None),
        (InviteCreated, a, None),
    ];
    let (by_bob, of_bob) = (
        format!("&actor={}", c.s.bob),
        format!("&target={}", c.s.bob),
    );
    for (who, token) in [("the owner", &alice), ("an admin", &carol)] {
        assert_eq!(log(token, "").await, untold, "{who}");
        // Asking for one person's entries doesn't tell either.
        assert_eq!(log(token, &by_bob).await, [], "{who}");
        assert_eq!(log(token, &of_bob).await, [], "{who}");
    }
    assert_eq!(log(&bob, "").await, told, "their own");
    c.runs_the_server(c.s.carol, true).await;
    assert_eq!(log(&carol, "").await, told, "runs the server too");
    assert_eq!(log(&carol, &by_bob).await, told[1..3]);
    assert_eq!(log(&carol, &of_bob).await, told[..1]);

    // The maker of a workspace's own link is told, as before.
    let own = c
        .link(&bob, c.s.ws_a, json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(c.revoke_in_a(&alice, &own).await, StatusCode::NO_CONTENT);
    assert_eq!(log(&alice, &by_bob).await, [(InviteCreated, b, None)]);
    assert_eq!(log(&alice, &of_bob).await, [(InviteRevoked, a, b)]);
    drop(kept);
}

/// Only its maker, and who stands above them, may revoke one: "Bob revoked a join link", without
/// whose, would say that it was Bob's.
#[sqlx::test(migrations = "./migrations")]
async fn the_log_doesnt_say_who_took_back_their_own_link_of_the_servers(pool: PgPool) {
    use AuditAction::{InviteCreated, InviteRevoked};
    let c = ctx(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.carol_joins_a(&alice, &carol).await;
    c.set_role(c.s.ws_a, c.s.bob, "admin").await;
    c.set_role(c.s.ws_a, c.s.carol, "admin").await;
    c.runs_the_server(c.s.bob, true).await;
    let (first, second) = (c.server_link(&bob).await, c.server_link(&bob).await);
    assert_eq!(c.revoke_in_a(&bob, &first).await, StatusCode::NO_CONTENT);
    assert_eq!(c.revoke_in_a(&alice, &second).await, StatusCode::NO_CONTENT);

    let (a, b) = (Some(c.s.alice), Some(c.s.bob));
    // Alice's own link, which carol joined with, is the oldest.
    let untold = [
        (InviteRevoked, a, None),
        (InviteRevoked, None, None),
        (InviteCreated, None, None),
        (InviteCreated, None, None),
        (InviteCreated, a, None),
    ];
    let told = [
        (InviteRevoked, a, b),
        (InviteRevoked, b, b),
        (InviteCreated, b, None),
        (InviteCreated, b, None),
        (InviteCreated, a, None),
    ];
    let (by_alice, by_bob, of_bob) = (
        format!("&actor={}", c.s.alice),
        format!("&actor={}", c.s.bob),
        format!("&target={}", c.s.bob),
    );
    for (who, token) in [("the owner", &alice), ("an admin", &carol)] {
        assert_eq!(c.links_log(token, "").await, untold, "{who}");
        assert_eq!(c.links_log(token, &by_bob).await, [], "{who}");
        assert_eq!(c.links_log(token, &of_bob).await, [], "{who}");
        // Whoever revokes somebody else's is named, and found.
        let alices = [untold[0], untold[4]];
        assert_eq!(c.links_log(token, &by_alice).await, alices, "{who}");
    }
    assert_eq!(c.links_log(&bob, "").await, told, "their own");
    c.runs_the_server(c.s.carol, true).await;
    assert_eq!(c.links_log(&carol, "").await, told, "runs the server too");
    assert_eq!(c.links_log(&carol, &by_bob).await, told[1..4]);
    assert_eq!(c.links_log(&carol, &of_bob).await, told[..2]);
    c.runs_the_server(c.s.bob, false).await;
    assert_eq!(c.links_log(&alice, "").await, untold, "nor who ran it once");

    // Whoever takes back a link of their own of the workspace's is named, as before.
    let own = c.link(&bob, c.s.ws_a, json!({})).await;
    let own = own.json().await.unwrap();
    assert_eq!(c.revoke_in_a(&bob, &own).await, StatusCode::NO_CONTENT);
    let bobs = [(InviteRevoked, b, b), (InviteCreated, b, None)];
    assert_eq!(c.links_log(&alice, &by_bob).await, bobs);
}

/// Not being told who made it changes nothing about who may revoke it.
#[sqlx::test(migrations = "./migrations")]
async fn who_may_revoke_a_link_of_the_servers_goes_by_its_maker(pool: PgPool) {
    let c = ctx(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.carol_joins_a(&alice, &carol).await;
    c.set_role(c.s.ws_a, c.s.carol, "admin").await;
    c.runs_the_server(c.s.bob, true).await;
    let mut links = Vec::new();
    for _ in 0..3 {
        links.push(c.server_link(&bob).await);
    }
    let gone = StatusCode::NO_CONTENT;
    assert_eq!(
        c.revoke_in_a(&carol, &links[0]).await,
        gone,
        "above a member"
    );
    c.set_role(c.s.ws_a, c.s.bob, "admin").await;
    let refused = c.revoke_in_a(&carol, &links[1]).await;
    assert_eq!(refused, StatusCode::FORBIDDEN, "level with an admin");
    assert_eq!(c.revoke_in_a(&alice, &links[1]).await, gone, "the owner");
    assert_eq!(c.revoke_in_a(&bob, &links[2]).await, gone, "their own");
    c.runs_the_server(c.s.alice, true).await;
    let owners = c.server_link(&alice).await;
    let refused = c.revoke_in_a(&carol, &owners).await;
    assert_eq!(refused, StatusCode::FORBIDDEN, "below the owner");
}
