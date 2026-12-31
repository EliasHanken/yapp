//! Shared helpers for HTTP integration tests: a seeded server on a random port.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::types::Uuid;
use sqlx::{PgPool, PgTransaction};
use time::{Date, OffsetDateTime};
use tokio::net::TcpStream;
use tokio::time::Instant;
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

/// How long a test waits for what should happen before it says it didn't: far longer than it
/// takes, on a busy machine too. Nothing that goes well takes this long.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// A day a month from now, for what must be planned ahead but within a year. Read from the
/// clock once, so it stays the same day for tests that run past midnight.
pub fn day_ahead() -> Date {
    static DAY: OnceLock<Date> = OnceLock::new();
    *DAY.get_or_init(|| (OffsetDateTime::now_utc() + time::Duration::days(30)).date())
}

/// The time by the clock of the database, which may be another computer's than this one. A time
/// the database wrote is held against this, not against `now_utc`.
pub async fn database_now(pool: &PgPool) -> OffsetDateTime {
    let now = sqlx::query_scalar("SELECT clock_timestamp()");
    now.fetch_one(pool).await.unwrap()
}

/// Whether `check` comes true within [`PATIENCE`].
pub async fn comes_true(mut check: impl AsyncFnMut() -> bool) -> bool {
    let give_up = Instant::now() + PATIENCE;
    while !check().await {
        if Instant::now() > give_up {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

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

/// A server's settings with docs on, which they are only if its operator says so (`--docs`).
pub fn with_docs() -> Config {
    Config {
        docs: true,
        ..Config::default()
    }
}

impl Ctx {
    pub async fn new(pool: PgPool) -> Ctx {
        Ctx::with_config(pool, Config::default()).await
    }

    /// [`Self::new`], on a server that has docs.
    pub async fn with_docs(pool: PgPool) -> Ctx {
        Ctx::with_config(pool, with_docs()).await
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
    /// The server started again, set up as `config` says.
    pub async fn restarted_as(self, config: Config) -> Ctx {
        self.srv.shutdown().await.unwrap();
        let state = AppState::with_config(self.pool.clone(), config);
        let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        Ctx { srv, ..self }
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

/// Two requests at once, met where the test wants them to: it holds a row both need, and lets
/// go once they wait. By chance they'd nearly always miss each other, and the test would say
/// nothing about what keeps them apart.
impl Ctx {
    /// The rows `sql` locks for `ids`, as a change in flight holds them.
    pub async fn hold(&self, sql: &'static str, ids: &[Uuid]) -> PgTransaction<'static> {
        let mut held = self.pool.begin().await.unwrap();
        let rows = sqlx::query(sql).bind(ids).fetch_all(&mut *held).await;
        assert!(!rows.unwrap().is_empty(), "nothing to hold: {sql}");
        held
    }

    /// Wait until a query waits for a row another holds.
    pub async fn someone_waits(&self) {
        self.so_many_wait(1).await;
    }

    /// [`Self::someone_waits`], for `many` queries at once.
    pub async fn so_many_wait(&self, many: i64) {
        let waiting = async || {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&self.pool)
            .await
            .unwrap()
        };
        let enough = comes_true(async || waiting().await >= many).await;
        assert!(enough, "too few wait for a row");
    }

    /// `first`, then `second`, which starts while `first` waits for what's `held` and ends up
    /// waiting too. Whoever takes the row for themselves gets it in that order.
    pub async fn one_behind_the_other<A, B>(
        &self,
        held: PgTransaction<'static>,
        first: impl Future<Output = A>,
        second: impl Future<Output = B>,
    ) -> (A, B) {
        let second = async {
            self.someone_waits().await;
            second.await
        };
        let let_go = async {
            self.so_many_wait(2).await;
            held.commit().await.unwrap();
        };
        let (first, second, ()) = tokio::join!(first, second, let_go);
        (first, second)
    }

    /// `slow` gets stuck on what's `held`, and all of `meanwhile` happens before it goes on.
    pub async fn overtaken<A, B>(
        &self,
        held: PgTransaction<'static>,
        slow: impl Future<Output = A>,
        meanwhile: impl Future<Output = B>,
    ) -> (A, B) {
        let overtaking = async {
            self.someone_waits().await;
            let done = meanwhile.await;
            held.commit().await.unwrap();
            done
        };
        tokio::join!(slow, overtaking)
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

    /// Which of `features` the server says it has.
    pub async fn server_lists(&self, token: &str, features: &[&str]) -> Vec<String> {
        let url = format!("ws://{}/v1/gateway", self.srv.addr);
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
        next_matching(&mut ws, "ready", |f| match f {
            ServerFrame::Ready(ready) => Some(ready.features),
            _ => None,
        })
        .await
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
