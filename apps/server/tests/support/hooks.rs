//! A test webhook and the helpers around it, for tests of event delivery (M3): a hook on
//! 127.0.0.1 that records what it gets, development delivery settings so it's allowed,
//! and registering, installing and posting to make events. Included by the tests that
//! need them (`#[path]`), next to `support/apps.rs` as `app_support`.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode as AxumStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::apps::{InstallAppResponse, RegisterAppResponse};
use yapp_protocol::events::EventEnvelope;
use yapp_protocol::http::MessageDto;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;

use super::support::Ctx;

/// How long a test waits for something that must happen. Generous because a shared CI
/// runner (Windows above all) can stall for seconds; a passing test never waits this long.
pub use super::support::PATIENCE;

/// What a test webhook received.
#[derive(Debug, Clone)]
pub struct Received {
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub answered: AxumStatus,
}

impl Received {
    pub fn envelope(&self) -> EventEnvelope {
        serde_json::from_slice(&self.body).unwrap()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers[name].to_str().unwrap()
    }
}

/// A webhook on 127.0.0.1 that records what it gets and answers `500` to the first
/// `fail_first` requests and to any body containing `poison`.
#[derive(Clone, Default)]
pub struct Hook {
    got: Arc<Mutex<Vec<Received>>>,
    fail_first: Arc<Mutex<usize>>,
}

impl Hook {
    pub async fn start(fail_first: usize) -> (Hook, SocketAddr) {
        let hook = Hook {
            fail_first: Arc::new(Mutex::new(fail_first)),
            ..Hook::default()
        };
        let state = hook.clone();
        let app = axum::Router::new().route(
            "/hook",
            axum::routing::post(move |headers: HeaderMap, body: Bytes| {
                let state = state.clone();
                async move {
                    let poisoned = String::from_utf8_lossy(&body).contains("poison");
                    let answered = {
                        let mut left = state.fail_first.lock().unwrap();
                        if *left > 0 || poisoned {
                            *left = left.saturating_sub(1);
                            AxumStatus::INTERNAL_SERVER_ERROR
                        } else {
                            AxumStatus::NO_CONTENT
                        }
                    };
                    state.got.lock().unwrap().push(Received {
                        headers,
                        body: body.to_vec(),
                        answered,
                    });
                    answered
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        (hook, addr)
    }

    pub fn received(&self) -> Vec<Received> {
        self.got.lock().unwrap().clone()
    }

    /// Wait until `done` holds for what was received.
    pub async fn until(&self, what: &str, done: impl Fn(&[Received]) -> bool) -> Vec<Received> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let got = self.received();
            if done(&got) {
                return got;
            }
            assert!(Instant::now() < deadline, "{what}: got {got:#?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub fn delivered(&self) -> Vec<EventEnvelope> {
        self.received()
            .iter()
            .filter(|r| r.answered.is_success())
            .map(Received::envelope)
            .collect()
    }
}

/// Fast retries and development webhooks, so a test webhook on 127.0.0.1 is allowed.
pub fn quick() -> Config {
    Config {
        delivery: DeliveryConfig {
            retry_after: vec![Duration::from_millis(50)],
            poll: Duration::from_millis(50),
            development: true,
            ..DeliveryConfig::default()
        },
        ..Config::default()
    }
}

pub const MESSAGE_EVENTS: &str = "events = [\"message.created\", \"message.updated\", \
                              \"message.deleted\", \"reaction.added\"]\n";

impl Ctx {
    pub async fn set_webhook(
        &self,
        token: &str,
        app: impl std::fmt::Display,
        url: Value,
    ) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/apps/{app}/webhook")))
            .bearer_auth(token)
            .json(&json!({ "url": url, "proof": { "password": super::support::PW } }))
            .send()
            .await
            .unwrap()
    }

    /// Register the app `id` as alice's, with `scopes` and `more`, send its webhooks to
    /// `hook` (if any), and install it into `ws_a`.
    pub async fn hooked_app(
        &self,
        alice: &str,
        id: &str,
        scopes: &[&str],
        more: &str,
        hook: Option<SocketAddr>,
    ) -> (RegisterAppResponse, InstallAppResponse) {
        let r = self
            .register(
                alice,
                &super::app_support::manifest_for(id, "1.0.0", scopes, more),
            )
            .await;
        assert_eq!(r.status(), StatusCode::OK, "register {id}");
        let app: RegisterAppResponse = r.json().await.unwrap();
        if let Some(addr) = hook {
            let r = self
                .set_webhook(alice, app.app.id, json!(format!("http://{addr}/hook")))
                .await;
            assert_eq!(r.status(), StatusCode::OK);
        }
        let r = self
            .install(alice, self.s.ws_a, app.app.id, "1.0.0", scopes)
            .await;
        assert_eq!(r.status(), StatusCode::OK, "install {id}");
        (app, r.json().await.unwrap())
    }

    pub async fn says(&self, token: &str, channel: ChannelId, body: &str) -> MessageId {
        let r = self
            .post(
                token,
                channel,
                json!({ "client_message_id": Uuid::now_v7(), "body": body }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<MessageDto>().await.unwrap().id
    }

    pub async fn queued(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app_events WHERE dead_at IS NULL")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Wait until no live event is queued. The sender removes a row only after the
    /// webhook has answered, so a test that saw the answer can still see the row.
    pub async fn drained(&self, what: &str) {
        let deadline = Instant::now() + PATIENCE;
        while self.queued().await > 0 {
            assert!(Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
