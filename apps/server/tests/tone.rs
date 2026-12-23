//! A workspace's tone: chosen by its owner and admins, told to everyone in it, and what
//! the templates start with.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::Tone;
use yapp_protocol::http::ListWorkspacesResponse;

impl Ctx {
    async fn choose_tone(&self, token: &str, tone: &str) -> StatusCode {
        let path = format!("/v1/workspaces/{}/tone", self.s.ws_a);
        let r = self.http.put(self.url(&path)).bearer_auth(token);
        r.json(&json!({ "tone": tone }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn tone(&self, token: &str, named: &str) -> Tone {
        let r = self.get(token, "/v1/workspaces").await;
        let list: ListWorkspacesResponse = r.json().await.unwrap();
        list.workspaces
            .iter()
            .find(|w| w.name == named)
            .unwrap()
            .tone
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn its_owner_chooses_and_everyone_there_is_told(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
        .bind(c.s.ws_a.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.tone(&bob, &name).await, Tone::Mixed);

    assert_eq!(c.choose_tone(&bob, "play").await, StatusCode::FORBIDDEN);
    assert_eq!(
        c.choose_tone(&alice, "carnival").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(c.tone(&bob, &name).await, Tone::Mixed);

    for _ in 0..2 {
        let chosen = c.choose_tone(&alice, "focus").await;
        assert_eq!(chosen, StatusCode::NO_CONTENT);
    }
    assert_eq!(c.tone(&bob, &name).await, Tone::Focus);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_for_friends_starts_lively(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    for (template, tone) in [
        ("friends", Tone::Play),
        ("gaming", Tone::Play),
        ("study", Tone::Mixed),
        ("blank", Tone::Mixed),
    ] {
        let r = c.http.post(c.url("/v1/workspaces")).bearer_auth(&alice);
        let body = json!({ "name": template, "template": template });
        let made = r.json(&body).send().await.unwrap();
        assert!(made.status().is_success(), "{template}: {}", made.status());
        assert_eq!(c.tone(&alice, template).await, tone, "{template}");
    }
}
