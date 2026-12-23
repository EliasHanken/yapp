//! Shared helpers for HTTP integration tests: a seeded server on a random port.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use yapp_domain::{ChannelId, Seq};
use yapp_protocol::gateway::{ClientFrame, Hello, ServerFrame};
use yapp_protocol::http::LoginResponse;
use yapp_server::app::Config;
use yapp_server::app::{AppState, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{Seeded, seed_basic_with_hash, server_pool};

pub const PW: &str = "pw-test-123";

/// An HTTP client for tests. reqwest is built with rustls and no default crypto provider
/// (slice 10), so every client is given its TLS configuration explicitly.
pub fn http() -> reqwest::Client {
    http_builder().build().unwrap()
}

/// [`http`], for a test that sets more about it.
pub fn http_builder() -> reqwest::ClientBuilder {
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        yapp_server::tls::crypto_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    reqwest::Client::builder().tls_backend_preconfigured(config)
}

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
        Ctx::on_pool(server_pool(&pool), config).await
    }

    /// A server on exactly `pool`, which the caller makes with `testing::server_pool_of`:
    /// for a test about how many connections a server needs.
    #[allow(dead_code)]
    pub async fn on_pool(pool: PgPool, config: Config) -> Ctx {
        let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
        let srv = spawn(
            AppState::with_config(pool.clone(), config),
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        Ctx {
            srv,
            http: http(),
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

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

impl Ctx {
    /// A gateway connection for `token`, once `ready` came: from then on, frames for
    /// its user are sent to it.
    pub async fn gateway(&self, token: &str) -> Ws {
        self.gateway_with(token, &["resume.v1"]).await
    }

    /// [`Self::gateway`], asking for `features`.
    pub async fn gateway_with(&self, token: &str, features: &[&str]) -> Ws {
        self.gateway_resuming(token, features, Default::default(), Default::default())
            .await
    }

    /// [`Self::gateway_with`], as an app whose cache holds each channel up to `resume`
    /// and its edits up to `revisions`.
    pub async fn gateway_resuming(
        &self,
        token: &str,
        features: &[&str],
        resume: BTreeMap<ChannelId, Seq>,
        revisions: BTreeMap<ChannelId, u64>,
    ) -> Ws {
        let url = format!("ws://{}/v1/gateway", self.srv.addr);
        let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
        let hello = ClientFrame::Hello(Hello {
            protocol: 1,
            token: token.into(),
            features: features.iter().map(|f| (*f).to_owned()).collect(),
            resume,
            revisions,
        });
        ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
            .await
            .unwrap();
        next_matching(&mut ws, "ready", |f| {
            matches!(f, ServerFrame::Ready(_)).then_some(())
        })
        .await;
        ws
    }
}

/// The first frame `pick` takes within two seconds, skipping the others.
pub async fn next_matching<T>(
    ws: &mut Ws,
    what: &str,
    pick: impl Fn(ServerFrame) -> Option<T>,
) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next())
            .await
            .unwrap_or_else(|_| panic!("{what} in time"))
            // A closed socket would otherwise answer at once, forever: a hang, not a failure.
            .unwrap_or_else(|| panic!("{what}, but the connection closed"));
        if let Ok(Message::Text(t)) = frame
            && let Ok(Some(frame)) = ServerFrame::decode(&t)
            && let Some(picked) = pick(frame)
        {
            return picked;
        }
    }
}
