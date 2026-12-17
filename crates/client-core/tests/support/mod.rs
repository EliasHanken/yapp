#![allow(dead_code)]

pub mod proxy;

use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;

use sqlx::PgPool;
use url::Url;
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState};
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
            // Generous: logins hash a password, and a Windows CI runner once took over
            // 10 s to answer one request (#33). Only a failing test waits this long.
            request_timeout: Duration::from_secs(30),
            link_check: Duration::from_secs(30),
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

    /// Shut the test server down gracefully. A test that ends with calls or rings still
    /// going should end with this: otherwise the server's tasks are still running when
    /// `#[sqlx::test]` deletes the test database, and with several tests in parallel
    /// its shared connections run out, so cleanup waits out sqlx's 30 s timeout.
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

/// How long a client may take to be back after the test server was down: past the
/// client's reconnect cap (30 s), since each attempt that failed meanwhile doubled its
/// wait (#33). Only a failing test waits this long.
pub const BACK_ONLINE: Duration = Duration::from_secs(35);

/// Wait until every one of `clients` has noticed that the server went away. Call it
/// after `Env::stop_server` and before `Env::start_server` when the test needs each
/// client on a new connection: right after the stop a client can still say `Online`,
/// because it hasn't read the close yet, and then `back_online` returns at once.
pub async fn noticed_down(clients: &[&ClientHandle]) {
    let all = || async {
        clients
            .iter()
            .all(|c| c.connection() != ConnectionState::Online)
    };
    assert!(
        eventually(BACK_ONLINE, all).await,
        "noticed the server stopped"
    );
}

/// Wait until every one of `clients` is connected again after `Env::start_server`.
/// A client that hasn't noticed the stop yet still looks connected, so when the test
/// needs a new connection, call [`noticed_down`] first.
pub async fn back_online(clients: &[&ClientHandle]) {
    let all = || async {
        clients
            .iter()
            .all(|c| c.connection() == ConnectionState::Online)
    };
    assert!(eventually(BACK_ONLINE, all).await, "back online");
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
