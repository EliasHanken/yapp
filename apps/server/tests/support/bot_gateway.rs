//! Helpers for tests that play a bot on the bot gateway (M3): connecting with its token
//! in the opening request's header, reading events and acking them. Included by the
//! tests that need them (`#[path]`).
#![allow(dead_code)]

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use yapp_domain::DeliveryId;
use yapp_protocol::bot_gateway::{BotClientFrame, BotServerFrame};
use yapp_protocol::events::EventEnvelope;

use super::support::{Ctx, Ws};

/// Open the gateway with `token` (if any) as the bearer; the HTTP status if refused.
pub async fn connect(c: &Ctx, token: Option<&str>) -> Result<Ws, u16> {
    let mut request = format!("ws://{}/v1/bot/gateway", c.srv.addr)
        .into_client_request()
        .unwrap();
    if let Some(token) = token {
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
    }
    match tokio_tungstenite::connect_async(request).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
        Err(e) => panic!("couldn't connect: {e}"),
    }
}

pub async fn send(ws: &mut Ws, frame: &BotClientFrame) {
    ws.send(Message::text(serde_json::to_string(frame).unwrap()))
        .await
        .unwrap();
}

/// A connection for `token`, once `ready` came.
pub async fn gateway(c: &Ctx, token: &str) -> Ws {
    let mut ws = connect(c, Some(token)).await.expect("let in");
    match next(&mut ws, Duration::from_secs(2)).await {
        Some(BotServerFrame::Ready { .. }) => ws,
        other => panic!("expected ready, got {other:?}"),
    }
}

/// The next frame within `within`, or `None`.
pub async fn next(ws: &mut Ws, within: Duration) -> Option<BotServerFrame> {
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
pub async fn event(ws: &mut Ws) -> EventEnvelope {
    match next(ws, Duration::from_secs(2)).await {
        Some(BotServerFrame::Event { event }) => *event,
        other => panic!("expected an event, got {other:?}"),
    }
}

pub async fn ack(ws: &mut Ws, delivery_id: DeliveryId) {
    send(ws, &BotClientFrame::Ack { delivery_id }).await;
}

/// The code the server closed with, within two seconds.
pub async fn closed_with(ws: &mut Ws) -> u16 {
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
