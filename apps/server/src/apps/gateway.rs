//! The bot gateway (ADR-0016 section 6, M3 slice 4b): events for apps without a webhook
//! address, over a WebSocket at `/v1/bot/gateway`, from the same queue and lanes as
//! webhooks ([`super::queue`]).
//!
//! - **In.** The bot's token is in the opening request's `Authorization: Bearer` header,
//!   never in a frame (M3 slice 9: a library logging frames can't log it). An unknown or
//!   missing token is `401` and one for a disabled installation or a switched-off app
//!   `403`, before any WebSocket exists; the first frame is the server's `ready`.
//! - **One per installation.** A new connection with the token replaces the one open
//!   (closed with `REPLACED`).
//! - **Lanes and acks.** Each lane's head is sent once due and re-checked, as for a
//!   webhook; the lane's next waits for the bot's `ack`. At most so many lanes are
//!   waiting for an ack at once. An event not acked in time is a failed attempt, retried
//!   with the same backoff and dead letters as webhooks.
//! - **Resume.** Nothing sent is recorded until it's acked or times out, so whatever a
//!   connection hadn't had acked is sent again, the same `delivery_id`, on the next one.
//! - **Live lines.** Which of its panels' sheets somebody looks at is told as it changes and
//!   at the start ([`super::panels::looked_at`]): only how it is now, so nothing is queued,
//!   acked or kept.
//! - **Voice rooms.** It hears how it is in each one it may play in, at the start too, and why it's
//!   out of one ([`super::speaking`]): the same way.
//! - **Out.** The token is checked again at each poll: once it stops working (disabled,
//!   removed, rotated, the app switched off) the connection closes with `REVOKED`. An agent's is
//!   checked as soon as its owner may do less, too ([`BotGateways::agents_look_again`]).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::HeaderMap;
use axum::response::Response;
use sqlx::FromRow;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use yapp_domain::{ChannelId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::bot_gateway::{BotClientFrame, BotServerFrame, MAX_BOT_FRAME_BYTES, close};

use crate::app::AppState;
use crate::apps::app_log::Problem;
use crate::apps::bot::{self, BotPrincipal};
use crate::apps::panels;
use crate::apps::queue::{self, Queued, Taken, Via};
use crate::apps::speaking;
use crate::error::AppError;
use crate::gateway::{close_with, send_bounded};

/// The bot gateway connections open, one per installation.
#[derive(Debug, Default)]
pub struct BotGateways {
    next: AtomicU64,
    open: Mutex<HashMap<Uuid, Open>>,
}

/// An installation's connection, as others reach it.
#[derive(Debug)]
struct Open {
    id: u64,
    replaced: CancellationToken,
    /// Who looks at its live sheets may have changed.
    watching: Arc<Notify>,
    /// Whose agent it is, and where, if it's one.
    agent: Option<(UserId, WorkspaceId)>,
    /// Its token may not work any more.
    look: Arc<Notify>,
}

impl BotGateways {
    /// Make a new connection the installation's one, ending the one open before.
    fn take_over(self: &Arc<Self>, principal: &BotPrincipal) -> Held {
        let installation = principal.installation.as_uuid();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (replaced, watching) = (CancellationToken::new(), Arc::new(Notify::new()));
        let look = Arc::new(Notify::new());
        let open = Open {
            id,
            replaced: replaced.clone(),
            watching: Arc::clone(&watching),
            agent: (principal.owner.as_ref()).map(|owner| (owner.id, principal.workspace)),
            look: Arc::clone(&look),
        };
        let before = self
            .open
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(installation, open);
        if let Some(old) = before {
            old.replaced.cancel();
        }
        Held {
            gateways: Arc::clone(self),
            installation,
            id,
            replaced,
            watching,
            look,
        }
    }

    /// The owners of the agents that `whose` picks may not have them any more: the connections
    /// open for those look at their token now, and not at the next poll.
    pub(crate) fn agents_look_again(&self, whose: impl Fn(UserId, WorkspaceId) -> bool) {
        let open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        for open in open.values() {
            if open.agent.is_some_and(|(owner, place)| whose(owner, place)) {
                open.look.notify_one();
            }
        }
    }

    /// The tokens of `installations` may have ended: as
    /// [`agents_look_again`](Self::agents_look_again).
    pub(super) fn look_again(&self, installations: &[InstallationId]) {
        let open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        for installation in installations {
            if let Some(open) = open.get(&installation.as_uuid()) {
                open.look.notify_one();
            }
        }
    }

    /// Who looks at the live sheets of `installation`'s bot may have changed: its connection
    /// tells it, if it has one.
    pub(super) fn watching_changed(&self, installation: InstallationId) {
        let open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(open) = open.get(&installation.as_uuid()) {
            open.watching.notify_one();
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
    watching: Arc<Notify>,
    look: Arc<Notify>,
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut open = self.gateways.open.lock().unwrap_or_else(|p| p.into_inner());
        if open
            .get(&self.installation)
            .is_some_and(|open| open.id == self.id)
        {
            open.remove(&self.installation);
        }
    }
}

/// `GET /v1/bot/gateway`: the token is checked before the connection is upgraded.
pub async fn upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, AppError> {
    let token = bot::bearer(&headers)
        .ok_or(AppError::Unauthorized)?
        .to_owned();
    let principal = bot::authenticate_any(&state, &token).await?;
    if principal.stopped {
        return Err(AppError::AgentsStopped);
    }
    Ok(ws
        .max_message_size(MAX_BOT_FRAME_BYTES)
        .max_frame_size(MAX_BOT_FRAME_BYTES)
        .on_upgrade(move |mut socket| async move {
            let code = run(&mut socket, &state, &token, &principal).await;
            close_with(&mut socket, code, state.config.send_timeout).await;
        }))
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

/// Each of installation `$1`'s lanes' first waiting event.
const HEADS: &str = concat!(
    queue::heads!(" AND e.installation_id = $1"),
    "SELECT e.id, ",
    queue::lane!(),
    " AS lane, e.next_attempt_at <= now() AS due, e.type = 'interaction' AS urgent \
     FROM heads e"
);

/// Serve one connection of `principal`, by `token`; the close code to end it with.
async fn run(
    socket: &mut WebSocket,
    state: &AppState,
    token: &str,
    principal: &BotPrincipal,
) -> u16 {
    let installation = principal.installation.as_uuid();
    let held = state.bot_gateways.take_over(principal);
    let ready = BotServerFrame::Ready {
        installation_id: principal.installation,
        app_id: principal.app,
        workspace_id: principal.workspace,
    };
    if send(socket, state, &ready).await.is_err() {
        return close::SERVER_RESTART;
    }
    let mut watched = HashSet::new();
    if (tell_watching(socket, state, principal, &mut watched).await).is_err() {
        return close::SERVER_RESTART;
    }
    let mut voice = speaking::Line::new(state);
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
            () = held.watching.notified() => {
                if (tell_watching(socket, state, principal, &mut watched).await).is_err() {
                    return close::SERVER_RESTART;
                }
            }
            news = voice.news(principal.installation) => {
                for frame in voice.frames(state, principal, news).await {
                    if send(socket, state, &frame).await.is_err() {
                        return close::SERVER_RESTART;
                    }
                }
            }
            () = held.look.notified() => {
                if !still_works(state, token).await {
                    return close::REVOKED;
                }
            }
            _ = tick.tick() => {
                if !still_works(state, token).await {
                    return close::REVOKED;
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
                        if let Some(u) = unacked.remove(&delivery_id.as_uuid()) {
                            acked(state, &u).await;
                            look = true;
                        }
                    }
                    Err(_) => return close::BAD_FRAME,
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

/// `token` works. Not known counts as yes: it's asked again soon, and by each call.
async fn still_works(state: &AppState, token: &str) -> bool {
    match bot::authenticate_any(state, token).await {
        Ok(bot) => !bot.stopped,
        Err(AppError::Unauthorized | AppError::AppDisabled) => false,
        Err(e) => {
            tracing::warn!(error = %e, "bot gateway: token check failed");
            true
        }
    }
}

/// Tell the bot which of its live sheets somebody looks at now and didn't before, and the other
/// way round; `told` is what it heard last. An error: it stopped reading.
async fn tell_watching(
    socket: &mut WebSocket,
    state: &AppState,
    principal: &BotPrincipal,
    told: &mut HashSet<(ChannelId, String, String)>,
) -> Result<(), ()> {
    let now = panels::looked_at(state, principal.installation);
    for (channel_id, panel_id, sheet) in now.symmetric_difference(told) {
        let frame = BotServerFrame::Watching {
            channel_id: *channel_id,
            panel_id: panel_id.clone(),
            sheet: sheet.clone(),
            on: now.contains(&(*channel_id, panel_id.clone(), sheet.clone())),
        };
        send(socket, state, &frame).await?;
    }
    *told = now;
    Ok(())
}

async fn acked(state: &AppState, u: &Unacked) {
    if let Err(e) = queue::delivered(&state.pool, &u.event, u.sent.elapsed()).await {
        tracing::warn!(error = %e, "bot gateway: recording an ack failed");
    }
}

/// The bot went away.
const CLOSE_NORMAL: u16 = 1000;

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
                let how = queue::Failed {
                    why: "unreadable event",
                    problem: Problem::Unreadable,
                    took: None,
                };
                let _ = queue::failed(&state.pool, &event, &how, &state.config.delivery).await;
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
            let how = queue::Failed {
                why: "not acked",
                problem: Problem::NotAcked,
                took: Some(u.sent.elapsed()),
            };
            queue::failed(&state.pool, &u.event, &how, &state.config.delivery).await?;
        }
    }
    Ok(())
}
