//! Carries out what [`Course`] says about going direct: asks the engine for the
//! connection, and passes what the two apps tell each other through the server.
//!
//! This device's addresses go out in two ways: written in an offer or an answer, and by
//! connecting. Once the engine takes the other side's offer or answer it sends packets to
//! the addresses in it, and whoever has those sees where they come from. So a try first
//! waits until they're in the room and then asks whether it may ([`allowed`]): your own
//! choice, read from the server then and there, your blocks and friends, and that nothing
//! is being called off. Right after that an offer is made or taken, and before what the
//! engine wrote is sent it's asked again whether you called anything off. Their answer is
//! taken only while the try it answers goes on: calling off ends that. The server checks
//! its own rule for both of you as it passes a signal on.

use std::sync::Arc;

use tokio::time::Instant;
use yapp_domain::{ChannelId, DirectConnections, UserId};
use yapp_protocol::direct_calls::{CallSignalRequest, DirectOffer};
use yapp_protocol::version::CALLS_DIRECT;

use super::Driver;
use crate::call::direct::course::{Course, Do, Pair, Situation, Unmade};
use crate::call::direct::signal::{Signal, SignalId, SignalKind};
use crate::call::direct::{DirectWord, Leave};
use crate::call::{BoxFuture, CallError, CallState, DirectNews, DirectTry, DirectWay};
use crate::engine::Shared;

/// Going direct, in the call there is.
pub(super) struct GoingDirect {
    course: Course,
    /// The step of a try under way; one at a time.
    step: Option<Step>,
    /// The run of the server its word is from.
    run: Option<String>,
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
            run: None,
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
        // Switched off: whatever the server or the other person says, nothing begins.
        if !self.sh.api.speaks(CALLS_DIRECT) {
            return;
        }
        // First, and whoever is in the call now: what you take back ends at once.
        if let DirectWord::CallOff(them) = &word {
            self.cut_direct(*them);
        }
        // Judged by who is in the call now.
        self.follow_direct();
        let (now, course) = (Instant::now(), &mut self.direct.course);
        let acts = match word {
            DirectWord::Said(room, DirectOffer::Offered) => course.offered(room, now),
            DirectWord::Said(room, DirectOffer::StillOffered) => course.still_offered(room, now),
            DirectWord::Said(room, DirectOffer::Withdrawn | DirectOffer::Unknown) => {
                course.withdrawn(room)
            }
            DirectWord::OfferedWithSeat(room, asked) => course.offered_with_seat(room, asked, now),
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
        // Offline it isn't known who is in it; they're as they were.
        if !self.server_is_sure() {
            return;
        }
        let sh = &self.sh;
        let room = sh.voice.here();
        let situation = Situation {
            room,
            them: room.and_then(|room| the_other(sh, room)),
            up: self.live.is_some(),
            away: sh.calls.lock().state == CallState::Reconnecting,
        };
        // Whoever it was with left, or you've blocked them, perhaps on another device.
        if let Some(with) = self.direct.course.with()
            && situation.them != Some(with.them)
        {
            self.cut_direct(Some(with.them));
        }
        let acts = self.direct.course.follow(situation, Instant::now());
        self.carry_out(acts);
    }

    /// Whether the server has said who is in the call, on this connection and in this run of
    /// it. The course goes by that, too.
    fn server_is_sure(&mut self) -> bool {
        let voice = &self.sh.voice;
        let (sure, run) = (voice.seats_known(), voice.run());
        let direct = &mut self.direct;
        if direct.run != run {
            direct.run = run;
            direct.course.restarted();
        }
        direct.course.sure(sure);
        sure
    }

    /// The course hears of it after: there's nothing left to close by then.
    fn cut_direct(&self, them: Option<UserId>) {
        if let Some(way) = self.live.as_ref().and_then(|live| live.call.direct()) {
            way.cut(them.map(|them| them.to_string()).as_deref());
        }
    }

    pub(super) fn direct_news(&mut self, of: DirectTry, news: DirectNews) {
        tracing::info!(?of, ?news, "the direct connection");
        let acts = self.direct.course.news(of, news, Instant::now());
        self.carry_out(acts);
    }

    pub(super) fn direct_turn(&mut self, turn: Turn) {
        self.server_is_sure();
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
    let leave = allowed_once_here(&sh, &*way, pair.them).await?;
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
    let leave = allowed_once_here(&sh, &*way, pair.them).await?;
    let making = way.answer(of, &pair.them.to_string(), offered);
    let sdp = making.await.map_err(failed)?;
    send(&sh, pair, leave, Signal::new(id, SignalKind::Answer, sdp)).await
}

/// [`allowed`], asked once `them` is in the room or was waited for: that can take seconds,
/// in which it may change.
async fn allowed_once_here(
    sh: &Shared,
    way: &dyn DirectWay,
    them: UserId,
) -> Result<Leave, Unmade> {
    way.arrives(&them.to_string()).await;
    allowed(sh, them).await
}

/// Whether your side allows a direct connection with `them` now.
async fn allowed(sh: &Shared, them: UserId) -> Result<Leave, Unmade> {
    let leave = sh.calls.calling_off.leave().ok_or(Unmade::Failed)?;
    // Read each time: it may have been changed on another device.
    let choice = sh.direct_connections().await.map_err(|e| {
        tracing::debug!(error = %e, "couldn't read who may connect directly");
        Unmade::Failed
    })?;
    chosen(choice, sh.knows_friend(them))?;
    still_allowed(sh, them, leave)
}

/// Whether `choice` allows it with someone who is a `friend`, or isn't, as far as is known.
fn chosen(choice: DirectConnections, friend: Option<bool>) -> Result<(), Unmade> {
    match (choice, friend) {
        (DirectConnections::Talk, _) | (DirectConnections::Friends, Some(true)) => Ok(()),
        (DirectConnections::Friends, None) => Err(Unmade::Failed),
        (DirectConnections::Friends, Some(false))
        | (DirectConnections::Never | DirectConnections::Unknown, _) => Err(Unmade::NotAllowed),
    }
}

/// Nothing was called off since `leave` was given, and the server knows who is in the call:
/// after a restart its rule holds for nobody until they're back in it.
fn still_allowed(sh: &Shared, them: UserId, leave: Leave) -> Result<Leave, Unmade> {
    if sh.blocks.contains(them) {
        return Err(Unmade::NotAllowed);
    }
    match sh.voice.seats_known() && sh.calls.calling_off.stands(leave) {
        true => Ok(leave),
        false => Err(Unmade::Failed),
    }
}

/// Send `signal`, with this device's addresses in it, to the other one in the call.
async fn send(sh: &Shared, pair: Pair, leave: Leave, signal: Signal) -> Result<(), Unmade> {
    let signal = signal.written().ok_or(Unmade::Failed)?;
    still_allowed(sh, pair.them, leave)?;
    let path = format!("/v1/calls/{}/signal", pair.room);
    let body = CallSignalRequest {
        signal: signal.into(),
    };
    match sh.api.send_json(reqwest::Method::POST, &path, &body).await {
        Ok(_) => Ok(()),
        // Not found, whatever the reason, may be for a moment only, such as their device
        // being offline. If it's for good the server says so (`withdrawn`).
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ClientHandle;

    /// However late it's taken back: nothing with an address in it is sent any more.
    #[tokio::test]
    async fn before_a_signal_goes_its_asked_again_whether_it_may() {
        let dir = tempfile::tempdir().unwrap();
        let c = ClientHandle::open_offline(&dir.path().join("c.sqlite3"), UserId::new())
            .await
            .unwrap();
        let (room, them) = (ChannelId::new(), UserId::new());
        let answer = || Signal::new(SignalId::new(), SignalKind::Answer, "answer".into());
        let leave = c.shared.calls.calling_off.leave().unwrap();
        let sent = send(&c.shared, Pair { room, them }, leave, answer()).await;
        assert_eq!(sent, Err(Unmade::Failed), "it's offline");
        c.shared.set_blocked(them, true);
        let sent = send(&c.shared, Pair { room, them }, leave, answer()).await;
        assert_eq!(sent, Err(Unmade::NotAllowed), "it wasn't tried");
    }

    #[test]
    fn friends_only_waits_for_the_list_and_the_rest_is_final() {
        use DirectConnections::{Friends, Never, Talk, Unknown};
        for friend in [Some(true), Some(false), None] {
            assert_eq!(chosen(Talk, friend), Ok(()));
            assert_eq!(chosen(Never, friend), Err(Unmade::NotAllowed));
            assert_eq!(chosen(Unknown, friend), Err(Unmade::NotAllowed));
        }
        assert_eq!(chosen(Friends, Some(true)), Ok(()));
        assert_eq!(chosen(Friends, Some(false)), Err(Unmade::NotAllowed));
        assert_eq!(chosen(Friends, None), Err(Unmade::Failed), "tried again");
    }
}
