//! The bot gateway (ADR-0016 section 6, M3 slice 4b): events for apps without a webhook
//! address, over a WebSocket at `/v1/bot/gateway`, from the same queue and lanes as
//! webhooks ([`super::queue`]).
//!
//! - **In.** The first frame is `hello` with the bot's token, within the gateway's hello
//!   timeout; an unknown token closes with `AUTH_FAILED`, one for a disabled installation
//!   or a switched-off app with `REVOKED`.
//! - **One per installation.** A new connection with the token replaces the one open
//!   (closed with `REPLACED`).
//! - **Lanes and acks.** Each lane's head is sent once due and re-checked, as for a
//!   webhook; the lane's next waits for the bot's `ack`. At most so many lanes are
//!   waiting for an ack at once. An event not acked in time is a failed attempt, retried
//!   with the same backoff and dead letters as webhooks.
//! - **Resume.** Nothing sent is recorded until it's acked or times out, so whatever a
//!   connection hadn't had acked is sent again, the same `delivery_id`, on the next one.
//! - **Out.** The token is checked again at each poll: once it stops working (disabled,
//!   removed, rotated, the app switched off) the connection closes with `REVOKED`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use sqlx::FromRow;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use yapp_protocol::bot_gateway::{BotClientFrame, BotServerFrame, MAX_BOT_FRAME_BYTES, close};

use crate::app::AppState;
use crate::apps::bot;
use crate::apps::queue::{self, Queued, Taken, Via};
use crate::error::AppError;
use crate::gateway::{close_with, send_bounded};

/// The bot gateway connections open, one per installation.
#[derive(Debug, Default)]
pub struct BotGateways {
    next: AtomicU64,
    open: Mutex<HashMap<Uuid, (u64, CancellationToken)>>,
}

impl BotGateways {
    /// Make a new connection the installation's one, ending the one open before.
    fn take_over(self: &Arc<Self>, installation: Uuid) -> Held {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let replaced = CancellationToken::new();
        let before = self
            .open
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(installation, (id, replaced.clone()));
        if let Some((_, old)) = before {
            old.cancel();
        }
        Held {
            gateways: Arc::clone(self),
            installation,
            id,
            replaced,
        }
    }
}

/// An installation's place in [`BotGateways`], given up when its connection ends.
struct Held {
    gateways: Arc<BotGateways>,
    installation: Uuid,
    id: u64,
    /// Cancelled when another connection takes over.
    replaced: CancellationToken,
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut open = self.gateways.open.lock().unwrap_or_else(|p| p.into_inner());
        if open
            .get(&self.installation)
            .is_some_and(|(id, _)| *id == self.id)
        {
            open.remove(&self.installation);
        }
    }
}

pub async fn upgrade(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.max_message_size(MAX_BOT_FRAME_BYTES)
        .max_frame_size(MAX_BOT_FRAME_BYTES)
        .on_upgrade(move |mut socket| async move {
            let code = run(&mut socket, &state).await;
            close_with(&mut socket, code, state.config.send_timeout).await;
        })
}

/// A lane: its channel, none, or an interaction's own.
type Lane = Option<Uuid>;

/// An event sent and not yet acked.
struct Unacked {
    lane: Lane,
    sent: Instant,
    event: Queued,
}

/// The first event waiting in each of an installation's lanes.
#[derive(FromRow)]
struct Head {
    id: Uuid,
    lane: Lane,
    due: bool,
    /// An interaction: sent before anything else.
    urgent: bool,
}

const HEADS: &str = concat!(
    "SELECT DISTINCT ON (",
    queue::lane!(),
    ") e.id, ",
    queue::lane!(),
    " AS lane, e.next_attempt_at <= now() AS due, e.type = 'interaction' AS urgent \
     FROM app_events e WHERE e.installation_id = $1 AND e.dead_at IS NULL ORDER BY ",
    queue::lane!(),
    ", e.ord"
);

/// Serve one connection; the close code to end it with.
async fn run(socket: &mut WebSocket, state: &AppState) -> u16 {
    let token = match hello(socket, state).await {
        Ok(token) => token,
        Err(code) => return code,
    };
    let principal = match bot::authenticate(&state.pool, &token).await {
        Ok(p) => p,
        Err(e) => return refused(e),
    };
    let installation = principal.installation.as_uuid();
    let held = state.bot_gateways.take_over(installation);
    let ready = BotServerFrame::Ready {
        installation_id: principal.installation,
        app_id: principal.app,
        workspace_id: principal.workspace,
    };
    if send(socket, state, &ready).await.is_err() {
        return close::SERVER_RESTART;
    }
    let config = &state.config.delivery;
    let mut unacked: HashMap<Uuid, Unacked> = HashMap::new();
    let mut queued = state.bot_events.subscribe();
    let mut tick = tokio::time::interval(config.poll);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The queue is read only when something may have changed: at the start, when events
    // were queued, at each poll, and after an ack. A ping costs nothing.
    let mut look = true;
    loop {
        if std::mem::take(&mut look) {
            match fill(socket, state, installation, &mut unacked).await {
                Ok(Fill::Done) => {}
                Ok(Fill::More) => look = true,
                Err(code) => return code,
            }
        }
        tokio::select! {
            () = held.replaced.cancelled() => return close::REPLACED,
            () = state.shutdown.cancelled() => return close::SERVER_RESTART,
            _ = queued.changed() => look = true,
            _ = tick.tick() => {
                match bot::authenticate(&state.pool, &token).await {
                    Ok(_) => {}
                    Err(AppError::Unauthorized | AppError::AppDisabled) => return close::REVOKED,
                    Err(e) => tracing::warn!(error = %e, "bot gateway: token check failed"),
                }
                if let Err(e) = expire(state, &mut unacked).await {
                    tracing::warn!(error = %e, "bot gateway: recording a missed ack failed");
                }
                look = true;
            }
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(text))) => match BotClientFrame::decode(&text) {
                    // An ack for something not waiting (acked twice, or after it timed
                    // out) changes nothing.
                    Ok(BotClientFrame::Ack { delivery_id }) => {
                        if unacked.remove(&delivery_id.as_uuid()).is_some() {
                            acked(state, delivery_id.as_uuid()).await;
                            look = true;
                        }
                    }
                    Ok(BotClientFrame::Hello { .. }) | Err(_) => return close::BAD_FRAME,
                },
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Binary(_))) => return close::BAD_FRAME,
                Some(Ok(Message::Close(_)) | Err(_)) | None => return CLOSE_NORMAL,
            },
            // More to look at: go round again (the other branches are as likely to win).
            () = std::future::ready(()), if look => {}
        }
    }
}

async fn acked(state: &AppState, id: Uuid) {
    if let Err(e) = queue::delivered(&state.pool, id).await {
        tracing::warn!(error = %e, "bot gateway: recording an ack failed");
    }
}

/// The bot went away.
const CLOSE_NORMAL: u16 = 1000;

/// The token from the first frame, or the close code.
async fn hello(socket: &mut WebSocket, state: &AppState) -> Result<String, u16> {
    let msg = tokio::time::timeout(state.config.hello_timeout, socket.recv())
        .await
        .map_err(|_| close::HELLO_TIMEOUT)?;
    match msg {
        Some(Ok(Message::Text(text))) => match BotClientFrame::decode(&text) {
            Ok(BotClientFrame::Hello { token }) => Ok(token),
            _ => Err(close::BAD_FRAME),
        },
        _ => Err(close::BAD_FRAME),
    }
}

fn refused(e: AppError) -> u16 {
    match e {
        AppError::Unauthorized => close::AUTH_FAILED,
        AppError::AppDisabled => close::REVOKED,
        other => {
            tracing::error!(error = %other, "bot gateway authentication failed");
            close::SERVER_RESTART
        }
    }
}

async fn send(socket: &mut WebSocket, state: &AppState, frame: &BotServerFrame) -> Result<(), ()> {
    let text = serde_json::to_string(frame).map_err(|_| ())?;
    send_bounded(
        socket,
        Message::Text(text.into()),
        state.config.send_timeout,
    )
    .await
}

/// Whether [`fill`] got through the queue.
enum Fill {
    Done,
    /// It stopped after [`FILL_ROUNDS`], events still being dropped: more next turn.
    More,
}

/// Rounds of [`fill`] before the connection gets a turn to read, close or shut down: a
/// long backlog in a channel the bot can no longer read is dropped a bit at a time.
const FILL_ROUNDS: usize = 32;

/// Send each free lane's head, if due and still for this bot, up to the bound on events
/// waiting for an ack. An error is the close code: the bot stopped reading.
async fn fill(
    socket: &mut WebSocket,
    state: &AppState,
    installation: Uuid,
    unacked: &mut HashMap<Uuid, Unacked>,
) -> Result<Fill, u16> {
    let bound = state.config.delivery.lanes_per_installation;
    // Again after an event was dropped at the re-check: its lane may have another.
    let mut again = true;
    let mut rounds = 0;
    while again && unacked.len() < bound {
        if rounds == FILL_ROUNDS {
            return Ok(Fill::More);
        }
        rounds += 1;
        again = false;
        let mut heads: Vec<Head> = match sqlx::query_as(HEADS)
            .bind(installation)
            .fetch_all(&state.pool)
            .await
        {
            Ok(heads) => heads,
            Err(e) => {
                tracing::warn!(error = %e, "bot gateway: reading the queue failed");
                return Ok(Fill::Done);
            }
        };
        heads.sort_by_key(|h| !h.urgent);
        for head in heads.into_iter().filter(|h| h.due) {
            if unacked.len() >= bound || unacked.values().any(|u| u.lane == head.lane) {
                continue;
            }
            let event = match queue::take(&state.pool, head.id, Via::Gateway).await {
                Ok(Taken::Send(event)) => *event,
                Ok(Taken::Nothing) => continue,
                Ok(Taken::Dropped) => {
                    again = true;
                    continue;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "bot gateway: re-checking an event failed");
                    continue;
                }
            };
            let Ok(envelope) = event.envelope() else {
                let _ = queue::failed(
                    &state.pool,
                    &event,
                    "unreadable event",
                    &state.config.delivery,
                )
                .await;
                continue;
            };
            let frame = BotServerFrame::Event {
                event: Box::new(envelope),
            };
            if send(socket, state, &frame).await.is_err() {
                return Err(close::SERVER_RESTART);
            }
            unacked.insert(
                event.id,
                Unacked {
                    lane: head.lane,
                    sent: Instant::now(),
                    event,
                },
            );
        }
    }
    Ok(Fill::Done)
}

/// Record a failed attempt for each event not acked in time; its lane frees up and it
/// comes again after the backoff.
async fn expire(state: &AppState, unacked: &mut HashMap<Uuid, Unacked>) -> anyhow::Result<()> {
    let limit = state.config.delivery.ack_timeout;
    let late: Vec<Uuid> = unacked
        .iter()
        .filter(|(_, u)| u.sent.elapsed() >= limit)
        .map(|(id, _)| *id)
        .collect();
    for id in late {
        if let Some(u) = unacked.remove(&id) {
            queue::failed(&state.pool, &u.event, "not acked", &state.config.delivery).await?;
        }
    }
    Ok(())
}
