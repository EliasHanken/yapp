//! Accounts by invite: instance admins create invites; people register with them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, error_code};
use yapp_domain::UserId;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AccountDto, CreateInviteResponse, ListInvitesResponse, ListWorkspacesResponse, LoginResponse,
};

const NEW_PW: &str = "dana's long password";

impl Ctx {
    async fn make_admin(&self, user: UserId, pool: &PgPool) {
        sqlx::query("UPDATE users SET instance_admin = true WHERE id = $1")
            .bind(user.as_uuid())
            .execute(pool)
            .await
            .unwrap();
    }

    async fn invite(&self, token: &str, body: Value) -> reqwest::Response {
        self.http
            .post(self.url("/v1/invites"))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn new_invite(&self, token: &str, body: Value) -> CreateInviteResponse {
        let r = self.invite(token, body).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn register(&self, invite: &str, username: &str, password: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/accounts"))
            .json(&json!({
                "invite": invite,
                "username": username,
                "display_name": "Dana Doe",
                "password": password,
            }))
            .send()
            .await
            .unwrap()
    }

    async fn account(&self, token: &str) -> AccountDto {
        let r = self.get(token, "/v1/account").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }
}

async fn admin_ctx(pool: PgPool) -> (Ctx, String) {
    let c = Ctx::new(pool.clone()).await;
    c.make_admin(c.s.alice, &pool).await;
    let token = c.login("alice").await;
    (c, token)
}

#[sqlx::test(migrations = "./migrations")]
async fn an_invited_person_registers_signed_in_and_joins_the_workspace(pool: PgPool) {
    let (c, admin) = admin_ctx(pool).await;
    let created = c
        .new_invite(&admin, json!({"workspace_id": c.s.ws_a}))
        .await;
    assert!(
        created.code.starts_with("yapp_i_"),
        "{}",
        created.code.len()
    );
    assert_eq!(created.invite.max_uses, 1);
    assert_eq!(
        created.invite.workspace_name.as_deref(),
        Some("Workspace A")
    );

    let mut admins = c.gateway_with(&admin, &["directory.v1"]).await;
    let r = c.register(&created.code, "Dana", NEW_PW).await;
    assert_eq!(r.status(), StatusCode::OK);
    support::next_matching(&mut admins, "who is there changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    let signed_in: LoginResponse = r.json().await.unwrap();
    assert_eq!(signed_in.user.username, "dana");
    assert_eq!(signed_in.user.display_name, "Dana Doe");

    let ws: ListWorkspacesResponse = c
        .get(&signed_in.token, "/v1/workspaces")
        .await
        .json()
        .await
        .unwrap();
    let names: Vec<_> = ws.workspaces.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["Workspace A"]);
    assert!(!c.account(&signed_in.token).await.instance_admin);
    assert!(c.account(&admin).await.instance_admin);

    // The new account can sign in normally too.
    let r = c
        .http
        .post(c.url("/v1/sessions"))
        .json(&json!({"username": "dana", "password": NEW_PW}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_invite_works_only_as_many_times_as_allowed(pool: PgPool) {
    let (c, admin) = admin_ctx(pool).await;
    let one = c.new_invite(&admin, json!({})).await;
    assert_eq!(
        c.register(&one.code, "dana", NEW_PW).await.status(),
        StatusCode::OK
    );
    let r = c.register(&one.code, "erin", NEW_PW).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_invite");

    let two = c.new_invite(&admin, json!({"max_uses": 2})).await;
    for name in ["frank", "gwen"] {
        assert_eq!(
            c.register(&two.code, name, NEW_PW).await.status(),
            StatusCode::OK
        );
    }
    assert_eq!(
        c.register(&two.code, "hank", NEW_PW).await.status(),
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn revoked_expired_and_unknown_invites_get_the_same_answer(pool: PgPool) {
    let (c, admin) = admin_ctx(pool.clone()).await;
    let revoked = c.new_invite(&admin, json!({})).await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/invites/{}", revoked.invite.id)))
        .bearer_auth(&admin)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let expired = c.new_invite(&admin, json!({})).await;
    sqlx::query("UPDATE invites SET expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(expired.invite.id.as_uuid())
        .execute(&pool)
        .await
        .unwrap();

    for code in [
        revoked.code.as_str(),
        expired.code.as_str(),
        "yapp_i_made-up",
    ] {
        let r = c.register(code, "dana", NEW_PW).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{code}");
        assert_eq!(error_code(r).await, "invalid_invite");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_taken_username_or_bad_fields_do_not_use_up_the_invite(pool: PgPool) {
    let (c, admin) = admin_ctx(pool).await;
    let invite = c.new_invite(&admin, json!({})).await;

    let r = c.register(&invite.code, "BOB", NEW_PW).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "username_taken");
    let r = c.register(&invite.code, "dana", "short").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");
    let r = c.register(&invite.code, "no spaces", NEW_PW).await;
    assert_eq!(error_code(r).await, "invalid_request");

    assert_eq!(
        c.register(&invite.code, "dana", NEW_PW).await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_instance_admins_manage_invites(pool: PgPool) {
    let (c, admin) = admin_ctx(pool).await;
    let invite = c.new_invite(&admin, json!({})).await;
    let bob = c.login("bob").await;

    let r = c.invite(&bob, json!({})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "forbidden");
    assert_eq!(
        c.get(&bob, "/v1/invites").await.status(),
        StatusCode::FORBIDDEN
    );
    let r = c
        .http
        .delete(c.url(&format!("/v1/invites/{}", invite.invite.id)))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c
        .http
        .post(c.url("/v1/invites"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn invite_options_are_bounded_and_the_list_shows_usable_invites(pool: PgPool) {
    let (c, admin) = admin_ctx(pool).await;
    for bad in [
        json!({"max_uses": 0}),
        json!({"max_uses": 101}),
        json!({"expires_in_hours": 0}),
        json!({"expires_in_hours": 721}),
    ] {
        let r = c.invite(&admin, bad.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = c
        .invite(
            &admin,
            json!({"workspace_id": "01900000-0000-7000-8000-0000000000ff"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let keep = c.new_invite(&admin, json!({"max_uses": 3})).await;
    let used = c.new_invite(&admin, json!({})).await;
    assert_eq!(
        c.register(&used.code, "dana", NEW_PW).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        c.register(&keep.code, "erin", NEW_PW).await.status(),
        StatusCode::OK
    );

    let list: ListInvitesResponse = c.get(&admin, "/v1/invites").await.json().await.unwrap();
    assert_eq!(list.invites.len(), 1, "used-up invites are not listed");
    assert_eq!(list.invites[0].id, keep.invite.id);
    assert_eq!(list.invites[0].uses, 1);
    let body = serde_json::to_string(&list).unwrap();
    assert!(!body.contains(&keep.code), "codes are shown only once");
}

#[sqlx::test(migrations = "./migrations")]
async fn failed_logins_slow_down_per_account(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let attempt = |password: &'static str| {
        c.http
            .post(c.url("/v1/sessions"))
            .json(&json!({"username": "alice", "password": password}))
            .send()
    };
    for _ in 0..5 {
        assert_eq!(
            attempt("wrong").await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }
    // The sixth attempt comes too soon, even with the right password.
    let r = attempt(PW).await.unwrap();
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key("retry-after"));
    // Other accounts are unaffected.
    c.login("bob").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_network_that_signed_in_before_is_not_slowed_by_failed_logins(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.login("alice").await; // trusted from here on (all test clients are 127.0.0.1)
    for _ in 0..7 {
        let r = c
            .http
            .post(c.url("/v1/sessions"))
            .json(&json!({"username": "alice", "password": "wrong"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    c.login("alice").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_has_a_limited_number_of_links_at_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let path = format!("/v1/workspaces/{}/invites", c.s.ws_a);
    let r = c.post_json(&alice, &path, &json!({})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let first: CreateInviteResponse = r.json().await.unwrap();
    // 98 more, and one that has ended and no longer counts.
    sqlx::query(
        "INSERT INTO invites (id, token_hash, workspace_id, created_by, max_uses, expires_at, \
             creates_accounts, issued_as) \
         SELECT gen_random_uuid(), sha256(n::text::bytea), workspace_id, created_by, 1, \
             CASE WHEN n = 0 THEN now() ELSE expires_at END, creates_accounts, issued_as \
         FROM invites, generate_series(0, 98) n",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    let last = c.post_json(&alice, &path, &json!({})).await;
    assert_eq!(last.status(), StatusCode::OK, "the hundredth");
    let over = c.post_json(&alice, &path, &json!({})).await;
    assert_eq!(over.status(), StatusCode::CONFLICT);
    let r = c
        .http
        .delete(c.url(&format!("{path}/{}", first.invite.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let again = c.post_json(&alice, &path, &json!({})).await;
    assert_eq!(again.status(), StatusCode::OK);
}
