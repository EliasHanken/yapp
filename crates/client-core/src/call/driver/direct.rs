//! Carries out what [`Course`] says about going direct: asks the engine for the
//! connection, and passes what the two apps tell each other through the server.
//!
//! This device's addresses go out in an offer or an answer, so every step that makes one
//! first asks whether it may ([`allowed`]): your own choice, read from the server then
//! and there, your blocks and friends, and that you called nothing off meanwhile, once
//! before the engine looks for addresses and again right before they're sent. The server
//! checks its own rule for both of you as it passes a signal on.

use std::sync::Arc;

use tokio::time::Instant;
use yapp_domain::{ChannelId, DirectConnections, UserId};
use yapp_protocol::direct_calls::{CallSignalRequest, DirectOffer};

use super::Driver;
use crate::api::ApiError;
use crate::call::direct::course::{Course, Do, Pair, Situation, Unmade};
use crate::call::direct::signal::{Signal, SignalId, SignalKind};
use crate::call::direct::{DirectWord, Leave};
use crate::call::{BoxFuture, CallError, DirectNews, DirectTry, DirectWay};
use crate::engine::Shared;

/// Going direct, in the call there is.
pub(super) struct GoingDirect {
    course: Course,
    /// The step of a try under way; one at a time.
    step: Option<Step>,
}

struct Step {
    of: DirectTry,
    done: BoxFuture<'static, Result<(), Unmade>>,
}

/// What [`GoingDirect::next`] waited for.
pub(super) enum Turn {
    Stepped(DirectTry, Result<(), Unmade>),
    /// The course has something to do now.
    Due,
}

impl GoingDirect {
    pub(super) fn new(me: UserId) -> GoingDirect {
        GoingDirect {
            course: Course::new(me),
            step: None,
        }
    }

    /// The call is over, or about to be: the engine ends what is beside it.
    pub(super) fn call_over(&mut self) {
        self.step = None;
        self.course.call_over();
    }

    /// Cancel-safe: a step under way stays under way.
    pub(super) async fn next(&mut self) -> Turn {
        let due = super::sleep_until(self.course.wake_at());
        let Some(step) = &mut self.step else {
            due.await;
            return Turn::Due;
        };
        let turn = tokio::select! {
            stepped = step.done.as_mut() => Turn::Stepped(step.of, stepped),
            () = due => return Turn::Due,
        };
        self.step = None;
        turn
    }
}

impl Driver {
    pub(super) fn direct_word(&mut self, word: DirectWord) {
        // Judged by who is in the call now.
        self.follow_direct();
        let (now, course) = (Instant::now(), &mut self.direct.course);
        let acts = match word {
            DirectWord::Said(room, DirectOffer::Offered) => course.offered(room, now),
            DirectWord::Said(room, DirectOffer::Withdrawn | DirectOffer::Unknown) => {
                course.withdrawn(room)
            }
            DirectWord::Signal { room, from, signal } => course.signal(room, from, signal, now),
            DirectWord::CallOff(them) => {
                let with = course.with().map(|pair| pair.them);
                match them.is_none() || them == with {
                    true => course.call_off(now),
                    false => Vec::new(),
                }
            }
        };
        self.carry_out(acts);
    }

    /// The call may have changed: who is in it, or whether there is one.
    pub(super) fn follow_direct(&mut self) {
        let sh = &self.sh;
        // Offline it isn't known who is in it; they're as they were.
        if !sh.voice.seats_known() {
            return;
        }
        let room = sh.voice.here();
        let situation = Situation {
            room,
            them: room.and_then(|room| the_other(sh, room)),
            up: self.live.is_some(),
        };
        let acts = self.direct.course.follow(situation, Instant::now());
        self.carry_out(acts);
    }

    pub(super) fn direct_news(&mut self, of: DirectTry, news: DirectNews) {
        tracing::info!(?of, ?news, "the direct connection");
        let acts = self.direct.course.news(of, news, Instant::now());
        self.carry_out(acts);
    }

    pub(super) fn direct_turn(&mut self, turn: Turn) {
        let (now, course) = (Instant::now(), &mut self.direct.course);
        let acts = match turn {
            Turn::Due => course.due(now),
            Turn::Stepped(_, Ok(())) => Vec::new(),
            Turn::Stepped(of, Err(why)) => course.failed(of, why, now),
        };
        self.carry_out(acts);
    }

    fn carry_out(&mut self, acts: Vec<Do>) {
        for act in acts {
            let way = self.live.as_ref().and_then(|live| live.call.direct());
            // This engine makes none: the call stays as it is.
            let Some(way) = way else { return };
            let sh = self.sh.clone();
            let (of, done): (_, BoxFuture<'static, _>) = match act {
                Do::Close => {
                    self.direct.step = None;
                    way.close();
                    continue;
                }
                Do::Listen(of) => {
                    way.listen(of, true);
                    continue;
                }
                Do::Offer(of, id, pair) => (of, Box::pin(offer(sh, way, of, id, pair))),
                Do::Answer(of, id, pair, sdp) => (of, Box::pin(answer(sh, way, of, id, pair, sdp))),
                Do::Accept(of, sdp) => {
                    let accepting = way.accept(of, sdp);
                    (of, Box::pin(async move { accepting.await.map_err(failed) }))
                }
            };
            self.direct.step = Some(Step { of, done });
        }
    }
}

/// The other person in `room`, if there's exactly one, and you haven't blocked them.
fn the_other(sh: &Shared, room: ChannelId) -> Option<UserId> {
    let states = sh.voice.in_channel(room);
    let mut others = states
        .iter()
        .map(|s| s.user_id)
        .filter(|u| *u != sh.user.id);
    let them = others.next()?;
    (others.next().is_none() && !sh.blocks.contains(them)).then_some(them)
}

async fn offer(
    sh: Arc<Shared>,
    way: Arc<dyn DirectWay>,
    of: DirectTry,
    id: SignalId,
    pair: Pair,
) -> Result<(), Unmade> {
    let leave = allowed(&sh, pair.them).await?;
    let making = way.offer(of, &pair.them.to_string());
    let sdp = making.await.map_err(failed)?;
    send(&sh, pair, leave, Signal::new(id, SignalKind::Offer, sdp)).await
}

async fn answer(
    sh: Arc<Shared>,
    way: Arc<dyn DirectWay>,
    of: DirectTry,
    id: SignalId,
    pair: Pair,
    offered: String,
) -> Result<(), Unmade> {
    let leave = allowed(&sh, pair.them).await?;
    let making = way.answer(of, &pair.them.to_string(), offered);
    let sdp = making.await.map_err(failed)?;
    send(&sh, pair, leave, Signal::new(id, SignalKind::Answer, sdp)).await
}

/// Whether your side allows a direct connection with `them` now.
async fn allowed(sh: &Shared, them: UserId) -> Result<Leave, Unmade> {
    let leave = sh.calls.calling_off.leave().ok_or(Unmade::Failed)?;
    // Read each time: it may have been changed on another device.
    let choice = sh.direct_connections().await.map_err(|e| {
        tracing::debug!(error = %e, "couldn't read who may connect directly");
        Unmade::Failed
    })?;
    let yes = match choice {
        DirectConnections::Talk => true,
        DirectConnections::Friends => sh.is_friend(them),
        DirectConnections::Never | DirectConnections::Unknown => false,
    };
    if !yes {
        return Err(Unmade::NotAllowed);
    }
    still_allowed(sh, them, leave)
}

/// Nothing was called off since `leave` was given.
fn still_allowed(sh: &Shared, them: UserId, leave: Leave) -> Result<Leave, Unmade> {
    if sh.blocks.contains(them) {
        return Err(Unmade::NotAllowed);
    }
    match sh.calls.calling_off.stands(leave) {
        true => Ok(leave),
        false => Err(Unmade::Failed),
    }
}

/// Send `signal`, with this device's addresses in it, to the other one in the call.
async fn send(sh: &Shared, pair: Pair, leave: Leave, signal: Signal) -> Result<(), Unmade> {
    let signal = signal.written().ok_or(Unmade::Failed)?;
    still_allowed(sh, pair.them, leave)?;
    let path = format!("/v1/calls/{}/signal", pair.room);
    let body = CallSignalRequest { signal };
    match sh.api.send_json(reqwest::Method::POST, &path, &body).await {
        Ok(_) => Ok(()),
        // Not found, whatever the reason: this call may not go direct.
        Err(ApiError::Status { status: 404, .. }) => Err(Unmade::NotAllowed),
        Err(e) => {
            tracing::debug!(error = %e, "couldn't send a direct connection's signal");
            Err(Unmade::Failed)
        }
    }
}

fn failed(e: CallError) -> Unmade {
    tracing::debug!(error = %e, "a direct connection wasn't made");
    Unmade::Failed
}
