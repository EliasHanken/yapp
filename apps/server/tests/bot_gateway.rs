//! The bot gateway (M3 slice 4b, ADR-0016 section 6): events for apps without a webhook
//! address, over a WebSocket, from the same queue as webhooks. The token in the first
//! frame; each lane's next event only after an ack; unacked events sent again after a
//! reconnect or a missed ack, with the same delivery id; one connection per installation;
//! and the connection ends when its token stops working.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
mod support;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;
use yapp_domain::{DeliveryId, MessageId};
use yapp_protocol::apps::InstallAppResponse;
use yapp_protocol::bot_gateway::{BotClientFrame, BotServerFrame, close};
use yapp_protocol::events::{Event, EventEnvelope};
use yapp_protocol::http::MessageDto;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;

const EVENTS: &str = "events = [\"message.created\", \"app.installed\", \"app.uninstalled\"]\n";

/// Fast retries and polling.
fn quick() -> Config {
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

async fn connect(c: &Ctx) -> Ws {
    let url = format!("ws://{}/v1/bot/gateway", c.srv.addr);
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

async fn send(ws: &mut Ws, frame: &BotClientFrame) {
    ws.send(Message::text(serde_json::to_string(frame).unwrap()))
        .await
        .unwrap();
}

/// A connection for `token`, once `ready` came.
async fn gateway(c: &Ctx, token: &str) -> Ws {
    let mut ws = connect(c).await;
    send(
        &mut ws,
        &BotClientFrame::Hello {
            token: token.into(),
        },
    )
    .await;
    match next(&mut ws, Duration::from_secs(2)).await {
        Some(BotServerFrame::Ready { .. }) => ws,
        other => panic!("expected ready, got {other:?}"),
    }
}

/// The next frame within `within`, or `None`.
async fn next(ws: &mut Ws, within: Duration) -> Option<BotServerFrame> {
    loop {
        let msg = tokio::time::timeout(within, ws.next()).await.ok()??.ok()?;
        match msg {
            Message::Text(text) => return Some(serde_json::from_str(&text).unwrap()),
            Message::Close(frame) => panic!("closed: {frame:?}"),
            _ => {}
        }
    }
}

/// The next event within two seconds.
async fn event(ws: &mut Ws) -> EventEnvelope {
    match next(ws, Duration::from_secs(2)).await {
        Some(BotServerFrame::Event { event }) => *event,
        other => panic!("expected an event, got {other:?}"),
    }
}

async fn ack(ws: &mut Ws, delivery_id: DeliveryId) {
    send(ws, &BotClientFrame::Ack { delivery_id }).await;
}

/// The code the server closed with, within two seconds.
async fn closed_with(ws: &mut Ws) -> u16 {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("closed in time");
        match msg {
            Some(Ok(Message::Close(Some(frame)))) => return u16::from(frame.code),
            Some(Ok(Message::Close(None))) | None | Some(Err(_)) => panic!("closed without a code"),
            Some(Ok(_)) => {}
        }
    }
}

fn created(e: &EventEnvelope) -> MessageId {
    match &e.event {
        Event::MessageCreated(d) => d.message.id,
        other => panic!("expected message.created, got {other:?}"),
    }
}

impl Ctx {
    /// alice's app `id`, without a webhook, installed into `ws_a`.
    async fn gateway_app(&self, alice: &str, id: &str) -> InstallAppResponse {
        self.bot_app(alice, id, &["messages:read"], EVENTS).await
    }

    async fn says(&self, token: &str, body: &str) -> MessageId {
        let r = self
            .post(
                token,
                self.s.a_general,
                json!({ "client_message_id": Uuid::now_v7(), "body": body }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<MessageDto>().await.unwrap().id
    }

    async fn waiting(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app_events WHERE dead_at IS NULL")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn events_come_in_lane_order_each_after_the_last_was_acked(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let installed = c.gateway_app(&alice, "com.example.gw").await;
    let first = c.says(&alice, "one").await;
    let second = c.says(&alice, "two").await;

    let mut ws = gateway(&c, &installed.token).await;
    // Two lanes: the channel's, and the one for events without a channel.
    let mut got = [event(&mut ws).await, event(&mut ws).await];
    got.sort_by_key(|e| e.event.type_name());
    assert_eq!(got[0].event.type_name(), "app.installed");
    assert_eq!(created(&got[1]), first);
    assert_eq!(got[1].installation_id, installed.installation.id);
    assert_eq!(
        next(&mut ws, Duration::from_millis(300)).await,
        None,
        "the channel's next event waits for the ack"
    );

    ack(&mut ws, got[1].delivery_id).await;
    let then = event(&mut ws).await;
    assert_eq!(created(&then), second);
    ack(&mut ws, then.delivery_id).await;
    ack(&mut ws, got[0].delivery_id).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while c.waiting().await > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "acked events leave the queue"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Live: a post while connected arrives at once.
    let third = c.says(&alice, "three").await;
    assert_eq!(created(&event(&mut ws).await), third);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_wasnt_acked_comes_again_after_a_reconnect_with_the_same_id(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let installed = c.gateway_app(&alice, "com.example.gw").await;
    c.says(&alice, "one").await;

    let mut ws = gateway(&c, &installed.token).await;
    let mut ids = vec![
        event(&mut ws).await.delivery_id,
        event(&mut ws).await.delivery_id,
    ];
    ws.close(None).await.unwrap();
    drop(ws);

    let mut ws = gateway(&c, &installed.token).await;
    let mut again = vec![
        event(&mut ws).await.delivery_id,
        event(&mut ws).await.delivery_id,
    ];
    ids.sort();
    again.sort();
    assert_eq!(again, ids);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_event_not_acked_in_time_is_a_failed_attempt_and_comes_again(pool: PgPool) {
    let mut config = quick();
    config.delivery.ack_timeout = Duration::from_millis(300);
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let installed = c.gateway_app(&alice, "com.example.gw").await;

    let mut ws = gateway(&c, &installed.token).await;
    let first = event(&mut ws).await;
    let again = event(&mut ws).await;
    assert_eq!(again.delivery_id, first.delivery_id);
    let (attempts, why): (i32, String) =
        sqlx::query_as("SELECT attempts, last_error FROM app_events WHERE id = $1")
            .bind(first.delivery_id.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert!(attempts >= 1, "{attempts}");
    assert_eq!(why, "not acked");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_connection_replaces_the_old_one(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let installed = c.gateway_app(&alice, "com.example.gw").await;

    let mut old = gateway(&c, &installed.token).await;
    let installed_event = event(&mut old).await;
    let mut new = gateway(&c, &installed.token).await;
    assert_eq!(closed_with(&mut old).await, close::REPLACED);
    // What the old one hadn't acked goes to the new one.
    assert_eq!(
        event(&mut new).await.delivery_id,
        installed_event.delivery_id
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_a_working_token_in_a_hello_gets_in(pool: PgPool) {
    let mut config = quick();
    config.hello_timeout = Duration::from_millis(300);
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let installed = c.gateway_app(&alice, "com.example.gw").await;

    let mut ws = connect(&c).await;
    send(
        &mut ws,
        &BotClientFrame::Hello {
            token: "yapp_bot_made-up".into(),
        },
    )
    .await;
    assert_eq!(closed_with(&mut ws).await, close::AUTH_FAILED);

    // A person's session token isn't a bot's.
    let mut ws = connect(&c).await;
    send(
        &mut ws,
        &BotClientFrame::Hello {
            token: alice.clone(),
        },
    )
    .await;
    assert_eq!(closed_with(&mut ws).await, close::AUTH_FAILED);

    let mut ws = connect(&c).await;
    send(
        &mut ws,
        &BotClientFrame::Ack {
            delivery_id: DeliveryId::from_uuid(Uuid::now_v7()),
        },
    )
    .await;
    assert_eq!(closed_with(&mut ws).await, close::BAD_FRAME);

    let mut ws = connect(&c).await;
    assert_eq!(closed_with(&mut ws).await, close::HELLO_TIMEOUT);

    let r = c.act(&alice, installed.installation.id, "disable").await;
    assert!(r.status().is_success());
    let mut ws = connect(&c).await;
    send(
        &mut ws,
        &BotClientFrame::Hello {
            token: installed.token.clone(),
        },
    )
    .await;
    assert_eq!(closed_with(&mut ws).await, close::REVOKED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_frame_a_bot_may_not_send_ends_the_connection(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let installed = c.gateway_app(&alice, "com.example.gw").await;
    let mut ws = gateway(&c, &installed.token).await;
    ws.send(Message::text(r#"{"type":"subscribe"}"#))
        .await
        .unwrap();
    assert_eq!(closed_with(&mut ws).await, close::BAD_FRAME);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_connection_ends_when_its_token_stops_working(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let a = c.gateway_app(&alice, "com.example.one").await;
    let b = c.gateway_app(&alice, "com.example.two").await;

    let mut ws = gateway(&c, &a.token).await;
    let r = c.act(&alice, a.installation.id, "disable").await;
    assert!(r.status().is_success());
    assert_eq!(closed_with(&mut ws).await, close::REVOKED);

    let mut ws = gateway(&c, &b.token).await;
    let r = c
        .post_json(
            &alice,
            &format!("/v1/installations/{}/token", b.installation.id),
            &json!({}),
        )
        .await;
    assert!(r.status().is_success());
    assert_eq!(closed_with(&mut ws).await, close::REVOKED, "rotated");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_with_a_webhook_gets_nothing_here_and_loses_nothing(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let installed = c.gateway_app(&alice, "com.example.gw").await;
    // Nothing listens there: webhook attempts fail, and the events stay queued.
    let r = c
        .http
        .put(c.url(&format!(
            "/v1/apps/{}/webhook",
            installed.installation.app_id
        )))
        .bearer_auth(&alice)
        .json(&json!({ "url": "http://127.0.0.1:9/hook" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    c.says(&alice, "one").await;

    let mut ws = gateway(&c, &installed.token).await;
    assert_eq!(next(&mut ws, Duration::from_millis(500)).await, None);
    assert_eq!(
        c.waiting().await,
        2,
        "nothing dropped for going the other way"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn removing_a_gateway_app_leaves_nothing_queued_for_it(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let installed = c.gateway_app(&alice, "com.example.gw").await;
    let mut ws = gateway(&c, &installed.token).await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{}", installed.installation.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    assert_eq!(closed_with(&mut ws).await, close::REVOKED);
    // app.uninstalled can only go by webhook: the token went with the installation.
    assert_eq!(c.waiting().await, 0);
}
