//! When a call goes direct, and when it comes back (fast voice slice 7b,
//! docs/plans/2026-12-22-direct.md "Calls: when they go direct, and back"): what to do
//! next, decided from what happened, with no clock, network or engine of its own. The
//! driver tells it what happens and carries out what it says (`driver/direct.rs`).
//!
//! - It goes direct only in a call the server offered it for (`call.direct`), with the one
//!   other person in it. Whoever has the lower user id makes the offer, the other answers.
//! - Once the connection works it's listened to after a moment ([`LISTEN_AFTER`]). The
//!   engine goes back to the media server's copy by itself, and says so.
//! - After a setback the next try, or the next time it's listened to, waits
//!   ([`FIRST_WAIT`]), twice as long each time: neither a network that comes and goes nor
//!   the other side offering anew may change what you hear every few seconds.
//! - Their offers are taken with a wait between them ([`BETWEEN_OFFERS`]), the latest one
//!   only: each costs a request and a new connection.
//! - It ends at once when the offer is withdrawn, the other person leaves, someone else
//!   comes in, or you call it off ([`Course::call_off`]).

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};

use super::DirectTry;
use super::signal::{Signal, SignalId, SignalKind};
use crate::call::DirectNews;

/// How long a new connection works before it's listened to.
const LISTEN_AFTER: Duration = Duration::from_secs(1);
/// The wait after a setback, doubled for each one after it, up to the longest.
const FIRST_WAIT: Duration = Duration::from_secs(5);
const LONGEST_WAIT: Duration = Duration::from_secs(5 * 60);
/// The least time from taking one of their offers to taking the next. An app offers anew no
/// sooner after a setback; one whose person joined again may wait this long.
const BETWEEN_OFFERS: Duration = FIRST_WAIT;
/// Listened to for this long, a connection has shown it holds: the waits start over.
const HOLDS: Duration = Duration::from_secs(60);
/// A try nothing came of by then is given up. The engine gives up sooner on one that
/// can't connect; this is for an offer nobody answers.
const TRY_FOR: Duration = Duration::from_secs(35);
/// How many of their offers are remembered, so none is taken twice. The server passes on
/// at most 30 signals a minute.
const REMEMBERED: usize = 256;

/// The one other person in the call, and the conversation it's in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pair {
    pub(crate) room: ChannelId,
    pub(crate) them: UserId,
}

/// The call, as it is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Situation {
    /// Where this device's seat is.
    pub(crate) room: Option<ChannelId>,
    /// The other person in it, if there is exactly one and you haven't blocked them.
    pub(crate) them: Option<UserId>,
    /// The call is up.
    pub(crate) up: bool,
    /// Its room is connecting again: nobody can be begun with until it's back.
    pub(crate) away: bool,
}

/// What the driver is to do, in order.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Do {
    /// Drop the step under way and close the connection.
    Close,
    /// Begin a try: make an offer, and send it.
    Offer(DirectTry, SignalId, Pair),
    /// Begin a try with what they offered, and send the answer.
    Answer(DirectTry, SignalId, Pair, String),
    /// Take their answer.
    Accept(DirectTry, String),
    /// Hear them directly.
    Listen(DirectTry),
}

/// Why a step of a try came to nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unmade {
    /// Your own choice doesn't allow it: not until it's offered again.
    NotAllowed,
    /// Anything else: later, perhaps.
    Failed,
}

#[derive(Debug)]
pub(crate) struct Course {
    me: UserId,
    /// The conversation whose call may go direct, says the server.
    offered: Option<ChannelId>,
    /// The call, while it's up with one other person.
    with: Option<Pair>,
    /// The call's room is connecting again.
    away: bool,
    /// The server can't be asked who is in the call, or whether it still may go direct:
    /// what there is goes on, and nothing begins.
    unsure: bool,
    /// Their latest offer, while the call isn't up, its room is connecting again, the
    /// server is away or its word isn't here yet, or the one before was taken just now.
    early: Option<(Pair, Signal)>,
    /// Which of their offers were taken, newest last.
    taken: VecDeque<SignalId>,
    /// When the last one was. The next waits a while ([`BETWEEN_OFFERS`]).
    last_taken: Option<Instant>,
    tries: u64,
    now: Stage,
    /// Setbacks since it last held.
    setbacks: u32,
}

#[derive(Debug, Clone, Copy)]
enum Stage {
    /// Through the media server, and nothing to do about it.
    Relay,
    /// The next offer goes out then.
    Waiting(Instant),
    /// A connection is being made.
    Trying {
        the_try: DirectTry,
        id: SignalId,
        /// Their answer may still come.
        asking: bool,
        until: Instant,
    },
    /// There is one.
    Made {
        the_try: DirectTry,
        /// It works: listened to from then on.
        listen: Option<Instant>,
        /// Told to listen.
        listening: bool,
    },
}

impl Course {
    pub(crate) fn new(me: UserId) -> Course {
        Course {
            me,
            offered: None,
            with: None,
            away: false,
            unsure: false,
            early: None,
            taken: VecDeque::new(),
            last_taken: None,
            tries: 0,
            now: Stage::Relay,
            setbacks: 0,
        }
    }

    /// The server says the call in `room` may go direct: from the start, whatever there
    /// was (someone's device is new in it).
    pub(crate) fn offered(&mut self, room: ChannelId, now: Instant) -> Vec<Do> {
        self.offered = Some(room);
        let mut acts = self.close();
        self.setbacks = 0;
        acts.extend(self.begin(now));
        acts
    }

    /// The answer with this device's seat, asked for at `asked`, says the same. The other
    /// person was told too, and their offer may have come before the answer did: they make
    /// no other, so what was begun with it goes on.
    pub(crate) fn offered_with_seat(
        &mut self,
        room: ChannelId,
        asked: Instant,
        now: Instant,
    ) -> Vec<Do> {
        let begun = self.last_taken.is_some_and(|at| at >= asked);
        match begun && self.offered == Some(room) {
            true => Vec::new(),
            false => self.offered(room, now),
        }
    }

    /// The server says it still may, as this device connects again: from the start if it
    /// missed the offer, and what there is goes on if it didn't.
    pub(crate) fn still_offered(&mut self, room: ChannelId, now: Instant) -> Vec<Do> {
        match self.offered == Some(room) {
            true => Vec::new(),
            false => self.offered(room, now),
        }
    }

    /// The server says it may not any more.
    pub(crate) fn withdrawn(&mut self, room: ChannelId) -> Vec<Do> {
        if self.offered != Some(room) {
            return Vec::new();
        }
        self.not_offered();
        self.close()
    }

    /// `from` sent `signal` in `room`.
    pub(crate) fn signal(
        &mut self,
        room: ChannelId,
        from: UserId,
        signal: Signal,
        now: Instant,
    ) -> Vec<Do> {
        let pair = Pair { room, them: from };
        match signal.kind {
            SignalKind::Offer if from < self.me && !self.taken.contains(&signal.id) => {
                self.early = Some((pair, signal));
                self.take_offer(now)
            }
            SignalKind::Answer if self.with == Some(pair) => match &mut self.now {
                Stage::Trying {
                    the_try,
                    id,
                    asking: asking @ true,
                    ..
                } if *id == signal.id => {
                    *asking = false;
                    vec![Do::Accept(*the_try, signal.sdp)]
                }
                _ => Vec::new(),
            },
            // Offered by the wrong side, taken before, or answering nothing of ours.
            SignalKind::Offer | SignalKind::Answer => Vec::new(),
        }
    }

    /// The call may have changed: who is in it, whether it's up, or which one it is.
    pub(crate) fn follow(&mut self, call: Situation, now: Instant) -> Vec<Do> {
        let pair = (call.room.zip(call.them)).map(|(room, them)| Pair { room, them });
        // An offer is for the two who were in the call then.
        if self.offered.is_some() && self.offered != pair.map(|pair| pair.room) {
            self.not_offered();
        }
        if self.early.as_ref().is_some_and(|(of, _)| Some(*of) != pair) {
            self.early = None;
        }
        self.away = call.away;
        let with = pair.filter(|_| call.up);
        if with == self.with {
            // One may have come while the room was away.
            return self.take_offer(now);
        }
        let mut acts = self.close();
        self.with = with;
        self.setbacks = 0;
        acts.extend(self.begin(now));
        acts
    }

    /// Whether the server is there and has said who is in the call. While it hasn't, nothing
    /// begins; what waited for that is due once it has.
    pub(crate) fn sure(&mut self, sure: bool) {
        self.unsure = !sure;
    }

    /// The server restarted. What waits to be answered was passed on by the one before.
    pub(crate) fn restarted(&mut self) {
        self.early = None;
    }

    /// The call ended, and any connection beside it. Whether it may go direct stands:
    /// the seat does.
    pub(crate) fn call_over(&mut self) {
        self.with = None;
        self.now = Stage::Relay;
    }

    /// You're changing who may connect to you directly: whatever there is ends now. If the
    /// change comes to nothing, or still allows it, it's tried again later.
    pub(crate) fn call_off(&mut self, now: Instant) -> Vec<Do> {
        self.early = None;
        match self.now {
            Stage::Relay | Stage::Waiting(_) => Vec::new(),
            Stage::Trying { .. } | Stage::Made { .. } => self.set_back(now),
        }
    }

    /// What the engine says of `the_try`'s connection.
    pub(crate) fn news(&mut self, of: DirectTry, news: DirectNews, now: Instant) -> Vec<Do> {
        if self.current() != Some(of) {
            return Vec::new();
        }
        match news {
            // It worked already.
            DirectNews::Works
                if matches!(
                    self.now,
                    Stage::Made {
                        listen: Some(_),
                        ..
                    }
                ) => {}
            DirectNews::Works => {
                let wait = match self.now {
                    // A new one, of the first try, or of one this side waited for.
                    Stage::Trying { .. } if self.setbacks == 0 || self.makes_offers() => {
                        LISTEN_AFTER
                    }
                    // Back after it went quiet, or made anew when they wanted.
                    _ => wait_after(self.setbacks),
                };
                self.now = Stage::Made {
                    the_try: of,
                    listen: Some(now + wait),
                    listening: false,
                };
            }
            DirectNews::Quiet => {
                self.count_setback(now);
                self.now = Stage::Made {
                    the_try: of,
                    listen: None,
                    listening: false,
                };
            }
            DirectNews::Over => {
                // Counted when it went quiet, if it did.
                if !matches!(self.now, Stage::Made { listen: None, .. }) {
                    self.count_setback(now);
                }
                self.wait(now);
            }
        }
        Vec::new()
    }

    /// A step of `the_try` came to nothing.
    pub(crate) fn failed(&mut self, of: DirectTry, why: Unmade, now: Instant) -> Vec<Do> {
        if self.current() != Some(of) {
            return Vec::new();
        }
        match why {
            Unmade::NotAllowed => {
                self.not_offered();
                self.close()
            }
            Unmade::Failed => self.set_back(now),
        }
    }

    /// When [`Course::due`] has something to do.
    pub(crate) fn wake_at(&self) -> Option<Instant> {
        self.stage_due().into_iter().chain(self.offer_due()).min()
    }

    /// When the offer that waits for its turn is to be taken, if nothing else is in its way.
    fn offer_due(&self) -> Option<Instant> {
        let (pair, _) = self.early.as_ref()?;
        (self.last_taken.map(|at| at + BETWEEN_OFFERS)).filter(|_| self.takes_of(*pair))
    }

    fn stage_due(&self) -> Option<Instant> {
        match self.now {
            Stage::Relay => None,
            Stage::Waiting(at) => (!self.unsure).then_some(at),
            Stage::Trying { until, .. } => Some(until),
            Stage::Made {
                listen, listening, ..
            } => listen.filter(|_| !listening),
        }
    }

    pub(crate) fn due(&mut self, now: Instant) -> Vec<Do> {
        if self.offer_due().is_some_and(|at| at <= now) {
            return self.take_offer(now);
        }
        if self.stage_due().is_none_or(|at| now < at) {
            return Vec::new();
        }
        match &mut self.now {
            Stage::Relay => Vec::new(),
            Stage::Waiting(_) => self.begin(now),
            Stage::Trying { .. } => self.set_back(now),
            Stage::Made {
                the_try, listening, ..
            } => {
                *listening = true;
                vec![Do::Listen(*the_try)]
            }
        }
    }

    /// The call, while it's up with one other person.
    pub(crate) fn with(&self) -> Option<Pair> {
        self.with
    }

    /// The pair, if this call may go direct now.
    fn may(&self) -> Option<Pair> {
        self.with.filter(|with| self.offered == Some(with.room))
    }

    /// Whether an offer of `pair`'s can be answered now.
    fn takes_of(&self, pair: Pair) -> bool {
        !self.away && !self.unsure && self.may() == Some(pair)
    }

    fn offers(&self, pair: Pair) -> bool {
        self.me < pair.them
    }

    fn makes_offers(&self) -> bool {
        self.with.is_some_and(|pair| self.offers(pair))
    }

    /// Make an offer if that's this side's to do, or take the one that came early.
    fn begin(&mut self, now: Instant) -> Vec<Do> {
        let Some(pair) = self.may() else {
            self.now = Stage::Relay;
            return Vec::new();
        };
        if !self.offers(pair) {
            return self.take_offer(now);
        }
        if self.unsure {
            self.now = Stage::Waiting(now);
            return Vec::new();
        }
        let id = SignalId::new();
        let the_try = self.start(id, true, now);
        vec![Do::Offer(the_try, id, pair)]
    }

    /// Answer the offer that came, if this call may go direct now: in place of whatever
    /// there is, since they made a new one. While the room is away it waits: nothing could
    /// take the place of what there is. So it does if one was taken just now.
    fn take_offer(&mut self, now: Instant) -> Vec<Do> {
        let waits = (self.last_taken).is_some_and(|at| now < at + BETWEEN_OFFERS);
        let ready = |(pair, _): &(Pair, Signal)| !waits && self.takes_of(*pair);
        if !self.early.as_ref().is_some_and(ready) {
            return Vec::new();
        }
        let Some((pair, signal)) = self.early.take() else {
            return Vec::new();
        };
        self.last_taken = Some(now);
        self.taken.push_back(signal.id);
        if self.taken.len() > REMEMBERED {
            self.taken.pop_front();
        }
        if self.current().is_some() {
            self.count_setback(now);
        }
        let mut acts = self.close();
        let the_try = self.start(signal.id, false, now);
        acts.push(Do::Answer(the_try, signal.id, pair, signal.sdp));
        acts
    }

    fn start(&mut self, id: SignalId, asking: bool, now: Instant) -> DirectTry {
        self.tries += 1;
        let the_try = DirectTry(self.tries);
        self.now = Stage::Trying {
            the_try,
            id,
            asking,
            until: now + TRY_FOR,
        };
        the_try
    }

    fn current(&self) -> Option<DirectTry> {
        match self.now {
            Stage::Relay | Stage::Waiting(_) => None,
            Stage::Trying { the_try, .. } | Stage::Made { the_try, .. } => Some(the_try),
        }
    }

    fn close(&mut self) -> Vec<Do> {
        let there_is = self.current().is_some();
        self.now = Stage::Relay;
        there_is.then_some(Do::Close).into_iter().collect()
    }

    fn not_offered(&mut self) {
        self.offered = None;
        self.early = None;
    }

    /// End what there is, and try again after a wait.
    fn set_back(&mut self, now: Instant) -> Vec<Do> {
        self.count_setback(now);
        let acts = self.close();
        self.wait(now);
        acts
    }

    fn count_setback(&mut self, now: Instant) {
        let held = matches!(self.now, Stage::Made { listen: Some(at), listening: true, .. }
            if now >= at + HOLDS);
        if held {
            self.setbacks = 0;
        }
        self.setbacks = self.setbacks.saturating_add(1);
    }

    /// The next try is due after a wait, if it's this side that makes offers.
    fn wait(&mut self, now: Instant) {
        self.now = match self.may() {
            Some(pair) if self.offers(pair) => Stage::Waiting(now + wait_after(self.setbacks)),
            _ => Stage::Relay,
        };
    }
}

/// How long to wait after so many setbacks in a row.
fn wait_after(setbacks: u32) -> Duration {
    let doubled = setbacks.saturating_sub(1).min(16);
    (FIRST_WAIT * 2_u32.pow(doubled)).min(LONGEST_WAIT)
}

#[cfg(test)]
mod tests;
