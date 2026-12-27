//! Arriving in a room someone moved you to (`voice.host.v1`, T84). The app says who moved
//! you, from where and to where, and only then, a moment later, does your microphone open
//! there: naming the feature promises that. Until both are done it stays closed, whatever
//! you press.
//!
//! What cuts that moment short leaves you muted, for you and the others to see, and
//! opening takes a press: a lost connection, a window that closes, a way back that fails,
//! or a move the server didn't explain. Leaving, or getting to another room yourself, ends
//! it.

use std::time::Duration;

use yapp_domain::{ChannelId, UserId};

use super::{State, VoiceChoice, VoiceInput, Voices, tell_kept, voice_changed, voice_input};
use crate::client::ClientHandle;
use crate::engine::Shared;

/// How long you have, once told, before an open microphone opens in the new room.
pub const MOVED_PAUSE: Duration = Duration::from_secs(1);

/// Someone moved you to another voice room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovedYou {
    pub by: UserId,
    /// Where you were: going back is joining it.
    pub from: ChannelId,
    pub to: ChannelId,
    /// Tells two moves apart that are otherwise the same.
    id: u64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Arrival {
    moved: MovedYou,
    /// The app has said it.
    said: bool,
    /// The microphone waits for the pause after that.
    waiting: bool,
}

impl Voices {
    /// `by` is moving your seat from `from` to `to`; the seat's own word follows.
    pub(crate) fn moved(&self, by: UserId, from: ChannelId, to: ChannelId) {
        let mut state = self.lock();
        // You're on your way out: the seat they moved is the one you left.
        if state.leaving == Some(from) {
            state.leaving = Some(to);
        }
        if state.left == Some(from) {
            state.left = Some(to);
            return;
        }
        state.moves += 1;
        let id = state.moves;
        state.talking = false;
        state.arrival = Some(Arrival {
            moved: MovedYou { by, from, to, id },
            said: false,
            waiting: true,
        });
    }

    /// The move that brought you to the room you're in.
    pub(crate) fn moved_you(&self) -> Option<MovedYou> {
        let state = self.lock();
        let arrival = state.arrival.filter(|a| state.here == Some(a.moved.to))?;
        Some(arrival.moved)
    }

    /// The move to say now: you're there, and not on your way elsewhere.
    fn moved_to_say(&self) -> Option<MovedYou> {
        let state = self.lock();
        let arrival = state.arrival.filter(|a| !a.said)?;
        let there = state.here == Some(arrival.moved.to) && state.joining.is_none();
        there.then_some(arrival.moved)
    }

    /// The app said `moved`. Returns whether the microphone waits for the pause now.
    fn moved_said(&self, moved: MovedYou) -> bool {
        if self.moved_to_say() != Some(moved) {
            return false;
        }
        let mut state = self.lock();
        let arrival = state.arrival.as_mut().filter(|a| a.moved == moved);
        arrival.is_some_and(|a| {
            a.said = true;
            a.waiting
        })
    }

    /// The pause after saying `moved` is over. On your way elsewhere, nothing opens: if
    /// you don't get there, it's said again.
    fn pause_over(&self, moved: MovedYou) {
        let mut state = self.lock();
        let going = state.joining.is_some();
        if let Some(arrival) = state
            .arrival
            .as_mut()
            .filter(|a| a.moved == moved && a.said)
        {
            arrival.said = !going;
            arrival.waiting &= going;
        }
    }

    /// Something came in between before the microphone opened. Returns whether it did:
    /// opening is no longer waited for.
    fn cut_short(&self) -> bool {
        let mut state = self.lock();
        let cut = (state.arrival.as_mut()).is_some_and(|a| std::mem::take(&mut a.waiting));
        if cut {
            state.talking = false;
        }
        cut
    }

    /// The microphone stays closed: you were moved, and it wasn't said yet, or only just. Or
    /// you're passing through.
    pub(super) fn arriving(&self) -> bool {
        let state = self.lock();
        state.passing
            || (state.arrival)
                .is_some_and(|a| !a.said || a.waiting || state.here != Some(a.moved.to))
    }
}

impl State {
    /// Your seat on this device goes from `here` to `to`. A move is over with the room it
    /// brought you to; a room nobody spoke of, neither you nor whoever moved you, you
    /// enter muted.
    pub(super) fn seat_goes(&mut self, to: Option<ChannelId>) {
        self.stay += 1;
        let moved_there = self.arrival.is_some_and(|a| Some(a.moved.to) == to);
        // Those on their way back were in the room you're leaving.
        self.others_back_by = None;
        if !moved_there {
            self.arrival = None;
        }
        if self.held_back.is_some_and(|(room, _)| Some(room) != to) {
            self.held_back = None;
        }
        let unasked = self.asked != to && !moved_there && self.here.is_some() && to.is_some();
        self.passing = unasked && self.joining.is_some();
        if unasked && !self.passing {
            self.enter_muted();
        }
    }

    /// You're staying in the room you were only passing: muted, like any nobody spoke of.
    pub(super) fn stays(&mut self) {
        if std::mem::take(&mut self.passing) {
            self.enter_muted();
        }
    }

    fn enter_muted(&mut self) {
        self.mine.wanted.self_mute = true;
        self.mine.unsent = true;
    }
}

/// See [`Voices::cut_short`]: an open microphone is muted then, which is still to tell the
/// server ([`tell_kept`]). Push-to-talk just takes a new press.
pub(crate) fn cut_short(sh: &Shared) {
    if !sh.voice.cut_short() {
        return;
    }
    if voice_input(sh) == VoiceInput::Open {
        let muted = |c| VoiceChoice {
            self_mute: true,
            ..c
        };
        sh.voice.choose(sh.user.id, muted);
    }
    voice_changed(sh);
}

impl ClientHandle {
    /// Someone moved you to the room you're in now; `None` once you're elsewhere.
    pub fn moved_you(&self) -> Option<MovedYou> {
        self.shared.voice.moved_you()
    }

    /// A move to tell the person about now, if there's one they haven't been told of. Ask
    /// on each [`crate::ClientEvent::VoiceChanged`], show it, and say so with
    /// [`Self::moved_said`]: their microphone stays closed until then.
    pub fn moved_to_say(&self) -> Option<MovedYou> {
        self.shared.voice.moved_to_say()
    }

    /// The person can see (and hear) that they were moved. If their microphone is to be
    /// open, it opens [`MOVED_PAUSE`] from now, when this ends; dropped before that, it
    /// stays closed.
    pub async fn moved_said(&self, moved: MovedYou) {
        let sh = &self.shared;
        if !sh.voice.moved_said(moved) {
            return;
        }
        tokio::select! {
            () = sh.cancel.cancelled() => {}
            () = tokio::time::sleep(MOVED_PAUSE) => {
                sh.voice.pause_over(moved);
                voice_changed(sh);
            }
        }
    }

    /// The person can't tell that they were moved (the window closed, or nothing to be
    /// heard behind others): if a move's pause isn't
    /// over, their microphone won't open by itself, and they're muted.
    pub async fn moved_unseen(&self) {
        cut_short(&self.shared);
        tell_kept(&self.shared);
    }
}

#[cfg(test)]
mod tests;
