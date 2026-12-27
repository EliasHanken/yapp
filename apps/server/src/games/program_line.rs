//! `GET /v1/bot/games` (`games.program.v1`): the connection of a game's own program. What goes
//! over it is in [`yapp_protocol::game_program`], and which tables it's at is decided in
//! [`super::programs`].

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::HeaderMap;
use axum::response::Response;
use futures_util::StreamExt as _;
use futures_util::stream::SplitStream;
use tokio::time::sleep;
use yapp_app_manifest::Scope;
use yapp_protocol::bot_gateway::close as bot_close;
use yapp_protocol::game_program::ProgramSays;
use yapp_protocol::game_tables::close as table_close;
use yapp_protocol::gateway::close;
use yapp_web_game::link::talk::{Allowance, LONGEST_HEARD, Message as Said};

use super::table_line::{AT_ONCE, Listens, Seen, goodbye, write};
use super::tables::{PROGRAM_SAYS, PROGRAM_SENDS, Program, ProgramHere, ProgramOver, Served};
use super::{players, programs};
use crate::app::AppState;
use crate::apps::api::{count, require};
use crate::apps::bot;
use crate::apps::limits::Use;
use crate::error::AppError;
use crate::gateway::TaskGauge;

/// The longest message of a program's, with what stands round it: the word, the table, the seat.
const LONGEST: usize = LONGEST_HEARD + 128;
/// How often it's looked at again whether it may be where it is, whatever nobody told us of.
const LOOKS_EVERY: Duration = Duration::from_secs(1);
/// When one that finds no place is to try again, in seconds.
const COMES_AGAIN_IN: u64 = 15;

/// The token is checked before the connection is upgraded: `401` for one that isn't there or
/// isn't known, `403` for an app that is stopped, hasn't the right `games` or is no game's
/// program, and `429` when there are as many connections as there may be.
pub async fn upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, AppError> {
    let token = bot::bearer(&headers).ok_or(AppError::Unauthorized)?;
    let token = token.to_owned();
    let bot = bot::authenticate(&state.pool, &token).await?;
    count(&state, &bot, Use::Read)?;
    require(&bot, Scope::Games)?;
    let whose = programs::whose(&state.pool, &bot).await?;
    let whose = whose.ok_or(AppError::Forbidden)?;
    let served = Served {
        app: bot.app,
        workspace: bot.workspace,
    };
    let place = state
        .tables
        .place_for(served, whose)
        .ok_or(AppError::RateLimited {
            retry_after_s: COMES_AGAIN_IN,
            limit: None,
        })?;
    Ok(ws
        .max_message_size(LONGEST)
        .max_frame_size(LONGEST)
        .write_buffer_size(AT_ONCE)
        .on_upgrade(move |socket| async move {
            let _alive = TaskGauge::enter(&state.gateway_tasks);
            let _place = place;
            let program = (state.tables).program(served, bot.installation, bot.user.id, token);
            talk(socket, &state, program).await;
        }))
}

/// Pass on what's said until it's gone, or may not be here any more.
async fn talk(socket: WebSocket, state: &AppState, program: ProgramHere) {
    let (mut to, mut from) = socket.split();
    let seen = Seen::default();
    let looks = async {
        // The one before it stays until it's known that this one may be here.
        if programs::may_come(state, &program).await {
            program.takes_its_place();
        }
        // From now on it can hear of a table at any moment, and this says which it heard of.
        programs::look(state, &program).await;
        program.tell_all_tables();
        let mut again = tokio::time::interval(LOOKS_EVERY);
        again.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        again.tick().await;
        loop {
            tokio::select! {
                _ = again.tick() => {}
                () = program.looks() => {}
            }
            programs::look(state, &program).await;
        }
    };
    let code = tokio::select! {
        // First whatever ends it: from that moment nothing more is passed on, either way.
        biased;
        over = program.over() => Some(match over {
            ProgramOver::Revoked => bot_close::REVOKED,
            ProgramOver::Replaced => bot_close::REPLACED,
            ProgramOver::TooSlow => table_close::TOO_SLOW,
            ProgramOver::TryAgain => close::SERVER_RESTART,
        }),
        () = state.shutdown.cancelled() => Some(close::SERVER_RESTART),
        code = read(&mut from, state, &program, &seen) => code,
        () = write(&mut to, state, &**program, &seen) => None,
        () = looks => None,
    };
    // The players hear it now. Saying goodbye can take as long as a dead line does.
    drop(program);
    if let Some(code) = code {
        goodbye(&mut to, state, code).await;
    }
}

/// Hear what it says until it's gone, or says something that is no word of ours: the code to
/// close with then.
async fn read(
    from: &mut SplitStream<WebSocket>,
    state: &AppState,
    program: &Arc<Program>,
    seen: &Seen,
) -> Option<u16> {
    let mut may_say = Allowance::of(Duration::from_secs(1), (PROGRAM_SAYS, PROGRAM_SENDS as f64));
    loop {
        seen.now_we_listen();
        let next = from.next().await;
        // Whatever it says waits here until it may, and nothing more is read meanwhile.
        seen.now_they_wait();
        // Everything counts, before it's even looked at. What it says to several counts again
        // for each of them.
        if let Some(Ok(message)) = &next {
            let bytes = length(message);
            while let Some(wait) = may_say.wait_for(bytes, Instant::now()) {
                sleep(wait).await;
            }
        }
        let text = match next {
            Some(Ok(Message::Text(text))) => text,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Binary(_))) => return Some(close::BAD_FRAME),
            Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
        };
        match serde_json::from_str::<ProgramSays<Said>>(&text) {
            Ok(ProgramSays::Forgot { player }) => {
                if !program.was_to_forget(player) {
                    continue;
                }
                match players::forgotten(&state.pool, program.installation, player).await {
                    Ok(()) => program.forgot(player),
                    // It's told again when it next comes.
                    Err(e) => {
                        tracing::warn!(error = %e, "noting that a player was forgotten failed")
                    }
                }
            }
            Ok(said) => {
                let (ProgramSays::Say { m, .. } | ProgramSays::Now { m, .. }) = &said else {
                    continue;
                };
                if m.text().len() > LONGEST_HEARD {
                    return Some(close::BAD_FRAME);
                }
                program.pass(said).await;
            }
            Err(_) => return Some(close::BAD_FRAME),
        }
    }
}

fn length(message: &Message) -> usize {
    match message {
        Message::Text(text) => text.len(),
        Message::Binary(data) | Message::Ping(data) | Message::Pong(data) => data.len(),
        Message::Close(_) => 0,
    }
}

impl Listens for Program {
    async fn something(&self) {
        Program::something(self).await;
    }

    fn take(&self, most: usize) -> Vec<Arc<str>> {
        Program::take(self, most)
    }

    /// Always: a program has to notice quickly that its own line is dead. Somebody's clock may
    /// run meanwhile.
    fn has_company(&self) -> bool {
        true
    }
}
