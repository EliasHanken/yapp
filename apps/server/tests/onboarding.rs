//! Beta slice 4: workspace sign-up links and landing channels. A workspace owner may make
//! a link that creates accounts, only while the instance allows it (`--workspace-sign-up`)
//! and only while they're still owner. An invite may name a landing channel, a public
//! channel of its workspace, which reaches only apps that ask (`onboarding.v1`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use futures_util::SinkExt as _;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, WorkspaceId};
use yapp_protocol::gateway::{ClientFrame, Hello, Ready, ServerFrame};
use yapp_protocol::http::{
    CreateInviteResponse, JoinWorkspaceResponse, ListInvitesResponse, ListWorkspacesResponse,
    LoginResponse,
};
use yapp_protocol::version::{FEATURES_HEADER, ONBOARDING};
use yapp_server::app::{AppState, Config, spawn};

const NEW_PW: &str = "dana's long password";

fn allowing() -> Config {
    Config {
        workspace_sign_up: true,
        ..Config::default()
    }
}

/// alice owns workspace A (bob is a member); carol owns B. Sign-up links allowed.
async fn ctx(pool: PgPool) -> Ctx {
    Ctx::with_config(pool, allowing()).await
}

impl Ctx {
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
    // Off: no link is made.
    let off = Ctx::new(pool.clone()).await;
    let alice = off.login("alice").await;
    let r = off
        .link(&alice, off.s.ws_a, json!({ "creates_accounts": true }))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "sign_up_off");

    // Made while on, then the operator turns it off: the link stops at once.
    let on = spawn(
        AppState::with_config(pool.clone(), allowing()),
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
async fn sign_ups_are_limited_per_instance_per_hour(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            sign_ups_per_instance: (2, Duration::from_secs(60 * 60)),
            ..allowing()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let link = c
        .sign_up_link(&alice, c.s.ws_a, json!({ "max_uses": 10 }))
        .await;
    // Failed attempts don't count: a stranger can't use up the hour with bad codes.
    for _ in 0..5 {
        let r = c.sign_up("yapp_i_unknown", "zed", true).await;
        assert_eq!(error_code(r).await, "invalid_invite");
    }
    for name in ["dana", "erin"] {
        assert_eq!(
            c.sign_up(&link.code, name, true).await.status(),
            StatusCode::OK
        );
    }
    let before = c.users().await;
    let r = c.sign_up(&link.code, "fred", true).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(c.users().await, before);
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

/// The `ready` frame `token`'s connection gets, asking for `features`, from `addr`.
async fn ready(addr: std::net::SocketAddr, token: &str, features: &[&str]) -> Ready {
    let url = format!("ws://{addr}/v1/gateway");
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.into(),
        features: features.iter().map(|f| (*f).to_owned()).collect(),
        resume: Default::default(),
        revisions: Default::default(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    support::next_matching(&mut ws, "ready", |f| match f {
        ServerFrame::Ready(r) => Some(r),
        _ => None,
    })
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn ready_says_whether_owners_may_make_sign_up_links(pool: PgPool) {
    let c = ctx(pool.clone()).await;
    let alice = c.login("alice").await;
    assert!(
        ready(c.srv.addr, &alice, &[ONBOARDING])
            .await
            .workspace_sign_up
    );
    assert!(
        !ready(c.srv.addr, &alice, &[]).await.workspace_sign_up,
        "only to apps that ask"
    );
    let off = spawn(AppState::new(pool), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    assert!(
        !ready(off.addr, &alice, &[ONBOARDING])
            .await
            .workspace_sign_up
    );
}
