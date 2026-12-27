//! `GET /v1/games/table` (`games.table.v1`): the connection a game's page talks over, one for
//! each player, apart from the gateway's. What goes over it is in
//! [`yapp_protocol::game_tables`], and who hears what is decided in [`super::tables`].
//!
//! Reading and writing go on beside each other, so a player whose line takes nothing is still
//! heard. A connection waits for its own line, because its own player says too much, or for its
//! turn when a table or all of them have sent all they may.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use futures_util::future::BoxFuture;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt as _, StreamExt as _};
use time::OffsetDateTime;
use tokio::time::{Instant, sleep, sleep_until, timeout};
use yapp_protocol::game_tables::{TableHello, close as table_close};
use yapp_protocol::gateway::close;
use yapp_protocol::version;
use yapp_web_game::link::talk::{Allowance, LONGEST_SAID, Said};

use super::tables::{AtTable, Over, Slot};
use crate::app::AppState;
use crate::auth;
use crate::client_addr::Client;
use crate::error::AppError;
use crate::gateway::{TaskGauge, close_with, expired};

/// What comes within this of the last message goes out with the next: ten people who walk are
/// 180 lines a second to each of them, and 30 messages this way.
const GATHERS: Duration = Duration::from_millis(33);
/// How much goes out as one message.
const AT_ONCE: usize = 32 * 1024;
/// How much of what a player may say in a second gathers while their line is slow: as in the
/// app ([`yapp_web_game::link::talk::Door::of_the_app`]). Who says more is read more slowly, so
/// it's lost to nobody.
const ROOM: Duration = Duration::from_secs(2);
/// Connections of one account at once: one is being replaced while the next comes.
pub const MOST_AN_ACCOUNT: usize = 3;

pub async fn upgrade(
    State(state): State<AppState>,
    client: Client,
    ws: WebSocketUpgrade,
) -> Result<Response, AppError> {
    let waiting = state
        .gateway_waiting
        .take(client.limit_key().clone())
        .ok_or(AppError::RateLimited {
            retry_after_s: state.config.hello_timeout.as_secs().max(1),
            limit: None,
        })?;
    Ok(ws
        .max_message_size(LONGEST_SAID)
        .max_frame_size(LONGEST_SAID)
        .read_buffer_size(LONGEST_SAID)
        .write_buffer_size(AT_ONCE)
        .on_upgrade(move |mut socket| async move {
            let _alive = TaskGauge::enter(&state.gateway_tasks);
            let limit = state.config.send_timeout;
            let hello = hello(&mut socket, &state).await;
            let come = match hello {
                Ok(hello) => come(&state, &hello).await,
                Err(code) => Err(code),
            };
            drop(waiting);
            match come {
                Ok(here) => talk(socket, &state, here).await,
                Err(code) => close_with(&mut socket, code, limit).await,
            }
        }))
}

/// Somebody at a table, for as long as they may be.
struct Here {
    at: AtTable,
    signed_in_until: OffsetDateTime,
    _place: crate::places::Place<yapp_domain::UserId>,
}

async fn hello(socket: &mut WebSocket, state: &AppState) -> Result<TableHello, u16> {
    let first = timeout(state.config.hello_timeout, socket.recv()).await;
    match first.map_err(|_| close::HELLO_TIMEOUT)? {
        Some(Ok(Message::Text(text))) => TableHello::read(&text).ok_or(close::BAD_FRAME),
        _ => Err(close::BAD_FRAME),
    }
}

/// Let whoever says `hello` in, or the code to close with.
async fn come(state: &AppState, hello: &TableHello) -> Result<Here, u16> {
    version::negotiate(hello.protocol).ok_or(close::UNSUPPORTED_PROTOCOL)?;
    let session = auth::authenticate(&state.pool, &hello.token).await;
    let session = session.map_err(|e| match e {
        AppError::Unauthorized => close::AUTH_FAILED,
        other => {
            tracing::error!(error = %other, "signing in to a game's table failed");
            close::SERVER_RESTART
        }
    })?;
    let user = session.user.id;
    let often = state.table_limiter.check(&user.to_string());
    often.map_err(|_| close::TOO_MANY_CONNECTIONS)?;
    let place = state.table_places.take(user);
    let place = place.ok_or(close::TOO_MANY_CONNECTIONS)?;
    // Their seat says all there is to say: whoever may not be in that channel, or not play
    // there, has none. It ends with whatever ends that, and so does this.
    let seat = (state.hub).seat_at_table(user, session.session_id, hello.table);
    let seat = seat.ok_or(table_close::NOT_YOUR_SEAT)?;
    let name = session.user.display_name;
    let at = state.tables.come(hello.table, seat, user, name);
    Ok(Here {
        at: at.map_err(|_| table_close::TOO_MANY_GAMES)?,
        signed_in_until: session.expires_at,
        _place: place,
    })
}

/// Pass on what's said until one of them is gone.
async fn talk(socket: WebSocket, state: &AppState, here: Here) {
    let (mut to, mut from) = socket.split();
    let seen = Seen::default();
    let code = tokio::select! {
        // First whatever ends it: from that moment nothing more is passed on, either way.
        biased;
        over = here.at.over() => Some(match over {
            Over::GotUp => table_close::NOT_YOUR_SEAT,
            Over::Replaced => table_close::REPLACED,
            Over::TooSlow => table_close::TOO_SLOW,
        }),
        () = state.shutdown.cancelled() => Some(close::SERVER_RESTART),
        () = expired(here.signed_in_until) => Some(close::SESSION_REVOKED),
        code = read(&mut from, &here.at, &seen) => code,
        () = write(&mut to, state, &here.at, &seen) => None,
    };
    // The others hear it now. Saying goodbye can take as long as a dead line does.
    drop(here.at);
    if let Some(code) = code {
        let reason = Utf8Bytes::from_static("");
        let goodbye = Message::Close(Some(CloseFrame { code, reason }));
        let _ = timeout(state.config.send_timeout, to.send(goodbye)).await;
    }
}

/// Hear what their page says until they're gone, or say something no app of ours does: the
/// code to close with then.
async fn read(from: &mut SplitStream<WebSocket>, at: &AtTable, seen: &Seen) -> Option<u16> {
    let mut may_say = Allowance::new(ROOM);
    // Where they stand, until it's their turn at the table: only the newest is kept.
    let stands = Slot::default();
    let mut passing: Passing<'_> = None;
    loop {
        seen.now_we_listen();
        let next = beside(&mut passing, from.next()).await;
        seen.now_they_wait();
        let text = match next {
            Some(Ok(Message::Text(text))) => text,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Binary(_))) => return Some(close::BAD_FRAME),
            Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
        };
        // Whoever says too much waits here, before it's even read: nobody else does.
        while let Some(wait) = may_say.wait_for(text.len(), Instant::now().into_std()) {
            beside(&mut passing, sleep(wait)).await;
        }
        match Said::read(&text) {
            Ok(said @ Said::Now { .. }) => {
                *stands.lock().unwrap_or_else(PoisonError::into_inner) = Some(said);
                if passing.is_none() {
                    passing = Some(Box::pin(at.pass(&stands)));
                }
            }
            Ok(said @ Said::Say { .. }) => {
                // Where they stood when they said it goes first.
                if let Some(before) = passing.take() {
                    before.await;
                }
                at.pass(&Slot::new(Some(said))).await;
            }
            Ok(_) | Err(_) => return Some(close::BAD_FRAME),
        }
    }
}

/// Something of theirs on its way to the others. It may have its turn already, and then those
/// after it wait: it's never left lying, but goes on [`beside`] whatever else is done.
type Passing<'a> = Option<BoxFuture<'a, ()>>;

async fn beside<T>(passing: &mut Passing<'_>, other: impl Future<Output = T>) -> T {
    let mut other = std::pin::pin!(other);
    loop {
        let Some(goes) = passing else {
            return other.await;
        };
        tokio::select! {
            biased;
            () = goes => *passing = None,
            done = &mut other => return done,
        }
    }
}

/// Since when we listen to them without hearing anything. `None`: they said something that we
/// haven't passed on yet. What they say after it isn't read, a sign of life neither, so they
/// aren't silent then.
#[derive(Default)]
struct Seen(Mutex<Option<Instant>>);

impl Seen {
    fn set(&self, to: Option<Instant>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = to;
    }

    fn now_we_listen(&self) {
        self.set(Some(Instant::now()));
    }

    fn now_they_wait(&self) {
        self.set(None);
    }

    /// Whether something came from them since `asked`, or they wait for us.
    fn answered(&self, asked: Instant) -> bool {
        let since = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        since.is_none_or(|since| since >= asked)
    }
}

/// Send them what waits for them until their line is gone.
async fn write(
    to: &mut SplitSink<WebSocket, Message>,
    state: &AppState,
    at: &AtTable,
    seen: &Seen,
) {
    let limit = state.config.send_timeout;
    let (often, seldom) = (state.config.game_table_ping, state.config.ping_interval);
    let mut look = tokio::time::interval(often);
    look.tick().await;
    // The last time they were asked for a sign of life, and whether it's still to come.
    let (mut asked, mut waits) = (Instant::now(), false);
    let mut gathers_until = Instant::now();
    loop {
        tokio::select! {
            () = at.something() => {
                sleep_until(gathers_until).await;
                loop {
                    let lines = at.take(AT_ONCE);
                    if lines.is_empty() {
                        break;
                    }
                    let text = Message::Text(lines.join("\n").into());
                    if !matches!(timeout(limit, to.send(text)).await, Ok(Ok(()))) {
                        return;
                    }
                }
                gathers_until = Instant::now() + GATHERS;
            }
            _ = look.tick() => {
                waits &= !seen.answered(asked);
                if waits && asked.elapsed() >= state.config.game_table_silent {
                    return;
                }
                // Others may wait for them, above all if they lead. Alone, nobody does.
                if waits || !at.has_company() && asked.elapsed() < seldom {
                    continue;
                }
                (asked, waits) = (Instant::now(), true);
                let ping = Message::Ping(Default::default());
                if !matches!(timeout(limit, to.send(ping)).await, Ok(Ok(()))) {
                    return;
                }
            }
        }
    }
}
