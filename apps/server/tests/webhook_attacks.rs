//! Webhooks under attack (M3 slice 9): what the server really sends, checked by the SDK
//! a bot uses, can't be replayed, altered or forged into running twice; and a webhook
//! address that turns out to be loopback, private or the cloud metadata service is
//! never connected to, nor is one a webhook redirects to.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/hooks.rs"]
mod hooks;
#[path = "support/mod.rs"]
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode as AxumStatus;
use hooks::{Hook, MESSAGE_EVENTS, Received, quick};
use sqlx::PgPool;
use support::Ctx;
use yapp_bot::webhook::{REPLAY_WINDOW, sign};
use yapp_bot::{Bot, BotToken, Client, WebhookRequest, WebhookSecret, WebhookVerifier};
use yapp_domain::InstallationId;
use yapp_protocol::apps::DeliveryDto;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;

/// A bot that counts the events it handled.
fn counting_bot(c: &Ctx, token: &str) -> (Bot, Arc<Mutex<usize>>) {
    let handled = Arc::new(Mutex::new(0));
    let count = Arc::clone(&handled);
    let client = Client::new(
        &format!("http://{}", c.srv.addr),
        BotToken::new(token).unwrap(),
    )
    .unwrap();
    let bot = Bot::new(client).on_event(move |_client, _event| {
        let count = Arc::clone(&count);
        async move {
            *count.lock().unwrap() += 1;
            Ok(())
        }
    });
    (bot, handled)
}

fn request<'a>(got: &'a Received, body: &'a [u8]) -> WebhookRequest<'a> {
    WebhookRequest {
        timestamp: Some(got.header("yapp-timestamp")),
        signature: Some(got.header("yapp-signature")),
        body,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_real_webhook_runs_once_and_a_replayed_altered_or_forged_one_never(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    let (app, installed) = c
        .hooked_app(
            &alice,
            "com.example.victim",
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(addr),
        )
        .await;
    let (other, _) = c
        .hooked_app(&alice, "com.example.forger", &[], "", None)
        .await;
    c.says(&alice, c.s.a_general, "pay 10 coins").await;
    let got = hook.until("the post's event", |g| !g.is_empty()).await;
    let got = &got[0];

    let (bot, handled) = counting_bot(&c, &installed.token);
    let verifier = WebhookVerifier::new(WebhookSecret::new(app.webhook_secret.clone()).unwrap());
    let genuine = request(got, &got.body);
    assert_eq!(bot.handle_webhook(&verifier, &genuine).await, 200);
    assert_eq!(*handled.lock().unwrap(), 1, "the real one runs");

    // Sent again as it was, within the replay window: answered, not run again.
    assert_eq!(bot.handle_webhook(&verifier, &genuine).await, 200);
    // The same, after the window: refused.
    let window = i64::try_from(REPLAY_WINDOW.as_secs()).unwrap();
    let sent_at: i64 = got.header("yapp-timestamp").parse().unwrap();
    let late = verifier.verify_at(&genuine, sent_at + window + 1);
    assert!(late.is_err(), "{late:?}");

    // Altered: the body changed, or a new timestamp put on the old signature.
    let altered = String::from_utf8(got.body.clone())
        .unwrap()
        .replace("10 coins", "99 coins");
    assert_ne!(altered.as_bytes(), got.body.as_slice());
    let r = bot
        .handle_webhook(&verifier, &request(got, altered.as_bytes()))
        .await;
    assert_eq!(r, 401, "a changed body");
    let earlier = (sent_at - 60).to_string();
    let restamped = WebhookRequest {
        timestamp: Some(&earlier),
        ..genuine
    };
    assert_eq!(
        bot.handle_webhook(&verifier, &restamped).await,
        401,
        "a new timestamp"
    );
    let now = time::OffsetDateTime::now_utc().unix_timestamp().to_string();

    // Forged: signed with another app's secret, or with none.
    let theirs = WebhookSecret::new(other.webhook_secret.clone()).unwrap();
    let forged_signature = sign(&theirs, now.parse().unwrap(), altered.as_bytes());
    let forged = WebhookRequest {
        timestamp: Some(&now),
        signature: Some(&forged_signature),
        body: altered.as_bytes(),
    };
    assert_eq!(bot.handle_webhook(&verifier, &forged).await, 401);
    let unsigned = WebhookRequest {
        signature: None,
        ..forged
    };
    assert_eq!(bot.handle_webhook(&verifier, &unsigned).await, 401);

    assert_eq!(*handled.lock().unwrap(), 1, "only the real one ever ran");
}

/// A listener that counts the connections made to it and answers none.
async fn counting_listener() -> (SocketAddr, Arc<Mutex<usize>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let connections = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&connections);
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            *counted.lock().unwrap() += 1;
            held.push(socket);
        }
    });
    (addr, connections)
}

impl Ctx {
    /// Point app `id`'s webhook at `url` behind the API's back: as if it was set before
    /// the address checks, or its name now resolves somewhere else.
    async fn force_webhook(&self, manifest_id: &str, url: &str) {
        sqlx::query("UPDATE apps SET webhook_url = $1 WHERE manifest_id = $2")
            .bind(url)
            .bind(manifest_id)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Wait for installation `id`'s first delivery attempt to be recorded.
    async fn last_delivery(&self, admin: &str, id: InstallationId) -> DeliveryDto {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(d) = self.installation(admin, id).await.last_delivery {
                return d;
            }
            assert!(Instant::now() < deadline, "a delivery attempt for {id}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_webhook_to_a_local_private_or_metadata_address_is_never_connected_to(pool: PgPool) {
    // Production delivery: only public addresses.
    let c = Ctx::with_config(
        pool,
        Config {
            delivery: DeliveryConfig {
                development: false,
                ..quick().delivery
            },
            ..Config::default()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let (local, connections) = counting_listener().await;
    let port = local.port();
    let addresses = [
        format!("https://127.0.0.1:{port}/hook"),
        format!("https://localhost:{port}/hook"),
        format!("https://[::ffff:127.0.0.1]:{port}/hook"),
        format!("https://2130706433:{port}/hook"),
        format!("http://127.0.0.1:{port}/hook"),
        "https://169.254.169.254/latest/meta-data/".to_owned(),
        "https://[fd00:ec2::254]/latest/meta-data/".to_owned(),
        "https://10.0.0.1/hook".to_owned(),
    ];
    let mut installations = Vec::new();
    for (n, address) in addresses.iter().enumerate() {
        let id = format!("com.example.ssrf{n}");
        let (_, installed) = c
            .hooked_app(&alice, &id, &[], "events = [\"app.installed\"]\n", None)
            .await;
        c.force_webhook(&id, address).await;
        installations.push((address, installed.installation.id));
    }
    for (address, id) in installations {
        let tried = c.last_delivery(&alice, id).await;
        // The guard's own words: an address that merely failed to connect would say
        // "couldn't connect" or "timed out".
        let why = tried.error.unwrap_or_default();
        assert!(why.starts_with("refused: "), "{address}: {why}");
    }
    assert_eq!(*connections.lock().unwrap(), 0, "nothing reached 127.0.0.1");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_webhook_that_redirects_is_a_failure_and_never_followed(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (target, target_addr) = Hook::start(0).await;
    let to = format!("http://{target_addr}/hook");
    let redirecting = axum::Router::new().route(
        "/hook",
        axum::routing::post(move || {
            let to = to.clone();
            async move { (AxumStatus::TEMPORARY_REDIRECT, [("location", to)]) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, redirecting).await });

    let (_, installed) = c
        .hooked_app(
            &alice,
            "com.example.redirect",
            &[],
            "events = [\"app.installed\"]\n",
            Some(addr),
        )
        .await;
    let tried = c.last_delivery(&alice, installed.installation.id).await;
    assert_eq!(tried.error.as_deref(), Some("HTTP 307"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(target.received().is_empty(), "the redirect wasn't followed");
}

/// A developer who isn't an instance admin may only use port 443 or 1024 and up. An
/// address on another port put in the database behind the API's back (or set while
/// they were an admin) is refused when sending, before any connection.
#[sqlx::test(migrations = "./migrations")]
async fn a_non_admins_webhook_on_a_low_port_is_refused_when_sending(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            delivery: DeliveryConfig {
                development: false,
                ..quick().delivery
            },
            ..Config::default()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let (_, installed) = c
        .hooked_app(
            &alice,
            "com.example.ssh",
            &[],
            "events = [\"app.installed\"]\n",
            None,
        )
        .await;
    c.set_instance_admin("alice", false).await;
    // A name, never looked up: the port is refused first.
    c.force_webhook("com.example.ssh", "https://hook.invalid:22/hook")
        .await;
    let tried = c.last_delivery(&alice, installed.installation.id).await;
    let why = tried.error.unwrap_or_default();
    assert!(why.starts_with("refused: a webhook's port"), "{why}");
}

/// A webhook that answers 200 after `wait`: never slow enough to strike, so it holds
/// every lane it's given for that long.
async fn slow_webhook(wait: Duration) -> SocketAddr {
    let slow = axum::Router::new().route(
        "/hook",
        axum::routing::post(move || async move {
            tokio::time::sleep(wait).await;
            AxumStatus::OK
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, slow).await });
    addr
}

/// One developer's apps with a backlog fill the instance, answering just under the slow
/// mark so the breaker never trips: another developer's event, queued after all of
/// theirs, still takes the next lane that frees, not the last one.
#[sqlx::test(migrations = "./migrations")]
async fn a_developer_filling_every_lane_cant_starve_another(pool: PgPool) {
    let answer = Duration::from_millis(800);
    let c = Ctx::with_config(
        pool,
        Config {
            delivery: DeliveryConfig {
                in_flight: 2,
                lanes_per_developer: 2,
                ..quick().delivery
            },
            ..Config::default()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let slow = slow_webhook(answer).await;
    for n in 0..3 {
        let id = format!("com.example.busy{n}");
        c.hooked_app(&alice, &id, &["messages:read"], MESSAGE_EVENTS, Some(slow))
            .await;
    }
    // Theirs, someone else's: bob's.
    sqlx::query("UPDATE apps SET developer_id = $1 WHERE manifest_id LIKE 'com.example.busy%'")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    for n in 0..10 {
        c.says(&alice, c.s.a_general, &format!("backlog {n}")).await;
    }
    // Three apps, eleven events each, two at a time: over thirteen seconds of backlog;
    // the next lane to free is at most one answer away.
    let (hook, addr) = Hook::start(0).await;
    let queued = Instant::now();
    c.hooked_app(
        &alice,
        "com.example.honest",
        &[],
        "events = [\"app.installed\"]\n",
        Some(addr),
    )
    .await;
    hook.until("the honest app's event", |g| !g.is_empty())
        .await;
    let waited = queued.elapsed();
    assert!(waited < answer * 4, "waited {waited:?} behind the backlog");
}
