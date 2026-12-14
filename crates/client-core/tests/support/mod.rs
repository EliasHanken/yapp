#![allow(dead_code)]

pub mod proxy;

use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;

use sqlx::PgPool;
use url::Url;
use yapp_client_core::{ClientConfig, ClientHandle};
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{Seeded, seed_basic_with_hash};

pub const PW: &str = "pw-e2e-123";

pub struct Env {
    pub srv: Option<RunningServer>,
    pub addr: SocketAddr,
    pub pool: PgPool,
    pub s: Seeded,
    pub dir: tempfile::TempDir,
}

pub fn server_config() -> Config {
    Config {
        sends_per_user: (100_000, Duration::from_secs(1)),
        ..Config::default()
    }
}

impl Env {
    pub async fn new(pool: PgPool) -> Env {
        Env::with_config(pool, server_config()).await
    }

    #[allow(dead_code)]
    pub async fn with_config(pool: PgPool, config: Config) -> Env {
        let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
        let srv = spawn(
            AppState::with_config(pool.clone(), config),
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        Env {
            addr: srv.addr,
            srv: Some(srv),
            pool,
            s,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    pub fn origin(&self) -> Url {
        Url::parse(&format!("http://{}", self.addr)).unwrap()
    }

    pub fn config(&self, origin: Url, name: &str) -> ClientConfig {
        ClientConfig {
            server_origin: origin,
            data_dir: self.dir.path().join(name),
            // Generous: logins hash a password, slow on small CI machines.
            request_timeout: Duration::from_secs(10),
            token_store: yapp_client_core::TokenStore::File,
            client_name: "YAPP test".into(),
            extra_root_certs: Vec::new(),
            call_engine: None,
        }
    }

    pub async fn client(&self, user: &str) -> ClientHandle {
        ClientHandle::login(self.config(self.origin(), user), user, PW)
            .await
            .unwrap()
    }

    pub async fn stop_server(&mut self) {
        if let Some(srv) = self.srv.take() {
            srv.shutdown().await.unwrap();
        }
    }

    pub async fn start_server(&mut self) {
        let srv = spawn(
            AppState::with_config(self.pool.clone(), server_config()),
            self.addr,
        )
        .await
        .unwrap();
        self.srv = Some(srv);
    }
}

/// Poll `check` until it returns true or `timeout` elapses.
pub async fn eventually<F, Fut>(timeout: Duration, mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if check().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
