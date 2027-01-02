#![allow(dead_code)]

pub mod proxy;

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use url::Url;
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState};
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::hub::Hub;
use yapp_server::testing::{Seeded, seed_basic_with_hash, server_pool};

pub const PW: &str = "pw-e2e-123";

/// What somebody shows before a server makes a token for them.
#[allow(dead_code)]
pub fn proof() -> Option<yapp_client_core::keys::Proof> {
    Some(yapp_client_core::keys::Proof {
        password: PW.to_owned(),
        code: None,
    })
}

pub struct Env {
    pub srv: Option<RunningServer>,
    /// The running server's hub, to send its connections what a test needs.
    pub hub: Arc<Hub>,
    /// The running server's state, to look at what it counted.
    pub state: AppState,
    pub addr: SocketAddr,
    /// Where clients reach it.
    origin: Url,
    pub pool: PgPool,
    pub s: Seeded,
    pub dir: tempfile::TempDir,
}

pub fn server_config() -> Config {
    Config {
        sends_per_user: (100_000, Duration::from_secs(1)),
        docs: true,
        ..Config::default()
    }
}

impl Env {
    pub async fn new(pool: PgPool) -> Env {
        Env::with_config(pool, server_config()).await
    }

    #[allow(dead_code)]
    pub async fn with_config(pool: PgPool, config: Config) -> Env {
        let pool = server_pool(&pool);
        let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
        let state = AppState::with_config(pool.clone(), config);
        let hub = state.hub.clone();
        let srv = spawn(state.clone(), "127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        Env {
            hub,
            state,
            addr: srv.addr,
            origin: Url::parse(&format!("http://{}", srv.addr)).unwrap(),
            srv: Some(srv),
            pool,
            s,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    /// Another server with the same database: every person, channel and account there has the
    /// same id as here, and neither server hears what's said on the other.
    #[allow(dead_code)]
    pub async fn with_the_same_ids(&self, config: Config) -> Env {
        let state = AppState::with_config(self.pool.clone(), config);
        let addr = "127.0.0.1:0".parse().unwrap();
        let srv = spawn(state.clone(), addr).await.unwrap();
        Env {
            hub: state.hub.clone(),
            state,
            addr: srv.addr,
            origin: Url::parse(&format!("http://{}", srv.addr)).unwrap(),
            srv: Some(srv),
            pool: self.pool.clone(),
            s: self.s,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    /// Only those who manage the workspace change `doc`.
    #[allow(dead_code)]
    pub async fn for_managers(&self, doc: yapp_domain::DocId) {
        let set = "UPDATE workspace_docs SET changers = 'managers' WHERE id = $1";
        let set = sqlx::query(set).bind(doc.as_uuid()).execute(&self.pool);
        set.await.unwrap();
    }

    /// A server that knows its own address, `http://localhost:<port>`, before it starts,
    /// for a `config` that has it in. Its clients use that one.
    pub async fn at_own_address(pool: PgPool, config: impl Fn(&str) -> Config) -> Env {
        let mut env = Env::new(pool).await;
        env.stop_server().await;
        // Another test may take the free port first: then another one.
        for _ in 0..20 {
            let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = free.local_addr().unwrap();
            drop(free);
            let origin = format!("http://localhost:{}", addr.port());
            let state = AppState::with_config(env.pool.clone(), config(&origin));
            if let Ok(srv) = spawn(state.clone(), addr).await {
                env.hub = state.hub.clone();
                (env.state, env.srv, env.addr) = (state, Some(srv), addr);
                env.origin = Url::parse(&origin).unwrap();
                return env;
            }
        }
        panic!("no port stayed free");
    }

    pub fn origin(&self) -> Url {
        self.origin.clone()
    }

    pub fn config(&self, origin: Url, name: &str) -> ClientConfig {
        ClientConfig {
            server_origin: origin,
            data_dir: self.dir.path().join(name),
            // Generous: logins hash a password, and a Windows CI runner once took over
            // 10 s to answer one request (#33). Only a failing test waits this long.
            request_timeout: Duration::from_secs(30),
            link_check: Duration::from_secs(30),
            app_settings: None,
            token_store: yapp_client_core::TokenStore::File,
            client_name: "YAPP test".into(),
            extra_root_certs: Vec::new(),
            call_engine: None,
            one_call: None,
            speech: None,
            features: yapp_protocol::version::app_features(),
            alone: Default::default(),
        }
    }

    pub async fn client(&self, user: &str) -> ClientHandle {
        ClientHandle::login(self.config(self.origin(), user), user, PW, None)
            .await
            .unwrap()
    }

    /// `user`'s device, talking to the server through `proxy`, so that it alone can be
    /// taken offline ([`cut_off`]).
    pub async fn client_via(&self, proxy: &proxy::FaultProxy, user: &str) -> ClientHandle {
        let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
        ClientHandle::login(self.config(origin, user), user, PW, None)
            .await
            .unwrap()
    }

    /// Shut the test server down gracefully. A test that ends with calls or rings still
    /// going should end with this: otherwise the server's tasks are still at work when
    /// `#[sqlx::test]` closes the pools and deletes the test database.
    pub async fn stop_server(&mut self) {
        if let Some(srv) = self.srv.take() {
            srv.shutdown().await.unwrap();
        }
    }

    pub async fn start_server(&mut self) {
        self.start_server_with(server_config()).await;
    }

    pub async fn start_server_with(&mut self, config: Config) {
        let state = AppState::with_config(self.pool.clone(), config);
        self.hub = state.hub.clone();
        self.state = state.clone();
        let srv = spawn(state, self.addr).await.unwrap();
        self.srv = Some(srv);
    }
}

/// Plain HTTP, for playing someone without a client: an admin, a bot, a newer app
/// (reqwest is built without a default crypto provider, so it gets one).
pub fn http() -> reqwest::Client {
    let config =
        rustls::ClientConfig::builder_with_provider(Arc::new(yapp_server::tls::crypto_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(config)
        .build()
        .unwrap()
}

/// How long to wait for what is to happen, however slow the machine: a runner has stood still
/// for 9 s. Nothing may take this long, and only a failing test does.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// How long a client may take to be back after the test server was down: past the
/// client's reconnect cap (30 s), since each attempt that failed meanwhile doubled its
/// wait (#33). Only a failing test waits this long.
pub const BACK_ONLINE: Duration = Duration::from_secs(35);

/// Take `c`, behind `proxy`, offline, and wait until it knows: what happens from here
/// on is missed until `proxy.set_accepting(true)` lets it back ([`back_online`]).
pub async fn cut_off(proxy: &proxy::FaultProxy, c: &ClientHandle) {
    proxy.set_accepting(false);
    proxy.cut_all().await;
    gone_offline(&[c]).await;
}

/// Wait until every one of `clients` knows it lost the server, after
/// `Env::stop_server` or a cut. Do so before [`back_online`]: until then a client
/// still shows Online from the connection that just died, and that passes it at once.
pub async fn gone_offline(clients: &[&ClientHandle]) {
    let all = || async {
        clients
            .iter()
            .all(|c| c.connection() != ConnectionState::Online)
    };
    assert!(eventually(Duration::from_secs(10), all).await, "offline");
}

/// Wait until every one of `clients` is connected: after signing in, or again after
/// `Env::start_server`, once they noticed the server was gone ([`gone_offline`]).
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
