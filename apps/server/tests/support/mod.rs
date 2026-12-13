//! Shared helpers for HTTP integration tests: a seeded server on a random port.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_protocol::http::LoginResponse;
use yapp_server::app::Config;
use yapp_server::app::{AppState, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{Seeded, seed_basic_with_hash};

pub const PW: &str = "pw-test-123";

pub struct Ctx {
    pub srv: RunningServer,
    pub http: reqwest::Client,
    pub s: Seeded,
    /// For arranging state the API offers no shortcut to.
    #[allow(dead_code)]
    pub pool: PgPool,
}

impl Ctx {
    pub async fn new(pool: PgPool) -> Ctx {
        Ctx::with_config(pool, Config::default()).await
    }

    pub async fn with_config(pool: PgPool, config: Config) -> Ctx {
        let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
        let srv = spawn(
            AppState::with_config(pool.clone(), config),
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        Ctx {
            srv,
            http: reqwest::Client::new(),
            s,
            pool,
        }
    }
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.srv.addr, path)
    }
    pub async fn login(&self, user: &str) -> String {
        let r = self
            .http
            .post(self.url("/v1/sessions"))
            .json(&json!({"username": user, "password": PW}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<LoginResponse>().await.unwrap().token
    }
    pub async fn post(
        &self,
        token: &str,
        channel: impl std::fmt::Display,
        body: Value,
    ) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{channel}/messages")))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }
    pub async fn post_json(&self, token: &str, path: &str, body: &Value) -> reqwest::Response {
        self.http
            .post(self.url(path))
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .unwrap()
    }

    pub async fn get(&self, token: &str, path: &str) -> reqwest::Response {
        self.http
            .get(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
}

pub async fn error_code(r: reqwest::Response) -> String {
    let v: Value = r.json().await.unwrap();
    v["error"]["code"].as_str().unwrap().to_owned()
}
