//! Own sessions (list, revoke) and password change.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use yapp_protocol::http::{ListSessionsResponse, LoginResponse};

#[path = "support/mod.rs"]
mod support;
use support::{Ctx, PW, error_code};

const NEW_PW: &str = "a much longer new password";

impl Ctx {
    async fn login_as(&self, user: &str, password: &str, agent: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/sessions"))
            .header(reqwest::header::USER_AGENT, agent)
            .json(&json!({"username": user, "password": password}))
            .send()
            .await
            .unwrap()
    }
    async fn token(&self, user: &str, agent: &str) -> String {
        let r = self.login_as(user, PW, agent).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<LoginResponse>().await.unwrap().token
    }
    async fn sessions(&self, token: &str) -> ListSessionsResponse {
        let r = self.get(token, "/v1/sessions").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }
    async fn revoke(&self, token: &str, id: impl std::fmt::Display) -> reqwest::Response {
        self.http
            .delete(self.url(&format!("/v1/sessions/{id}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
    async fn change_password(&self, token: &str, current: &str, new: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/account/password"))
            .bearer_auth(token)
            .json(&json!({"current_password": current, "new_password": new}))
            .send()
            .await
            .unwrap()
    }
    async fn status_of(&self, token: &str) -> StatusCode {
        self.get(token, "/v1/workspaces").await.status()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn session_list_shows_only_own_live_sessions_with_labels(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let desktop = c.token("alice", "YAPP desktop (macos)").await;
    let cli = c.token("alice", "yapp-cli/0.0.1").await;
    let _bob = c.token("bob", "YAPP desktop (linux)").await;
    let gone = c.token("alice", "old laptop").await;
    assert_eq!(
        c.http
            .delete(c.url("/v1/sessions/current"))
            .bearer_auth(&gone)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );

    let list = c.sessions(&desktop).await.sessions;
    let mut labels: Vec<_> = list.iter().filter_map(|s| s.label.clone()).collect();
    labels.sort();
    assert_eq!(labels, ["YAPP desktop (macos)", "yapp-cli/0.0.1"]);
    let current: Vec<_> = list.iter().filter(|s| s.current).collect();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].label.as_deref(), Some("YAPP desktop (macos)"));
    assert!(c.sessions(&cli).await.sessions.iter().any(|s| s.current));
}

#[sqlx::test(migrations = "./migrations")]
async fn revoking_another_own_session_signs_it_out(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let keep = c.token("alice", "desktop").await;
    let other = c.token("alice", "phone").await;
    let other_id = c
        .sessions(&other)
        .await
        .sessions
        .into_iter()
        .find(|s| s.current)
        .unwrap()
        .id;
    assert_eq!(
        c.revoke(&keep, other_id).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.status_of(&other).await, StatusCode::UNAUTHORIZED);
    assert_eq!(c.status_of(&keep).await, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_elses_session_cannot_be_revoked_or_seen(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.token("alice", "desktop").await;
    let bob = c.token("bob", "desktop").await;
    let bob_id = c.sessions(&bob).await.sessions[0].id;
    let r = c.revoke(&alice, bob_id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(c.status_of(&bob).await, StatusCode::OK);
    assert!(
        c.sessions(&alice)
            .await
            .sessions
            .iter()
            .all(|s| s.id != bob_id)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn password_change_signs_out_other_sessions_and_keeps_this_one(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let here = c.token("alice", "desktop").await;
    let elsewhere = c.token("alice", "phone").await;
    let r = c.change_password(&here, PW, NEW_PW).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    assert_eq!(c.status_of(&here).await, StatusCode::OK);
    assert_eq!(c.status_of(&elsewhere).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        c.login_as("alice", PW, "x").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        c.login_as("alice", NEW_PW, "x").await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn password_change_rejects_a_wrong_current_or_weak_new_password(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.token("alice", "desktop").await;

    let wrong = c.change_password(&t, "not my password", NEW_PW).await;
    assert_eq!(wrong.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(wrong).await, "wrong_password");
    assert_eq!(c.status_of(&t).await, StatusCode::OK, "session survives");

    let weak = c.change_password(&t, PW, "short").await;
    assert_eq!(weak.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(weak).await, "invalid_request");
    assert_eq!(c.login_as("alice", PW, "x").await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn password_change_guesses_are_rate_limited(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.token("alice", "desktop").await;
    for _ in 0..10 {
        let r = c.change_password(&t, "guess", NEW_PW).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
    }
    let r = c.change_password(&t, PW, NEW_PW).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}
