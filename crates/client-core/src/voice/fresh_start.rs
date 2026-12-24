//! A YAPP that has just started is in no call: the microphone opens by a press, never by
//! itself (AGENT.md §15.1). The server may still hold the seat this device had before a
//! crash or a quit, though. That's given back, so nobody sees you in a room you aren't in,
//! and your next join carries the mute it had.
//!
//! An app that only got its connection back goes on with its call. Another device's seat
//! isn't said to be here. And a second copy of the app on this computer has the same seat
//! as the first, which may be in a call with it: that's left to it, and the second is in a
//! call only once you join there.
//!
//! A seat from a join the app gave up on ("couldn't join") is given back the same way: it
//! may come long after, and nothing opens by itself then either.

use std::sync::Arc;
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, UserId};

use super::{Voices, voice_changed};
use crate::engine::Shared;

/// How long before a seat is given back. What the server said while the connection was stuck
/// comes all at once: your other device may have the seat by now, and leaving would take it
/// from there.
const SETTLES_WITHIN: Duration = Duration::from_millis(250);
/// When the server couldn't be told, it's told again: that long after, doubling up to this.
const AGAIN_LONGEST: Duration = Duration::from_secs(5);

/// What the gateway's word on this device's seat means for this client.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Seat {
    AsSaid,
    /// It's from before this client started: to be given back in this room.
    FromBefore(ChannelId),
    /// It's from a join given up on: to be given back in this room.
    Late(ChannelId),
    /// It's the other copy's, or at least nothing this one asked for.
    NotOurs,
}

impl Voices {
    /// Another client had this account open here when this one started.
    pub(crate) fn beside_another(&self) {
        self.lock().beside_another = true;
    }

    /// See [`seat_said`].
    pub(super) fn said(&self, me: UserId, here: Option<ChannelId>) -> Seat {
        let whose = self.whose_seat(me, here);
        self.set_here(here.filter(|_| whose != Seat::NotOurs));
        whose
    }

    /// The gateway says this device's seat is `here`. Out of voice, only a seat in the room
    /// it asked for puts it in one. Any other counts as left if it can be this client's: from
    /// before it started (the first time), or from a join without an answer.
    fn whose_seat(&self, me: UserId, here: Option<ChannelId>) -> Seat {
        let mut state = self.lock();
        let first = !std::mem::replace(&mut state.seat_told, true);
        state.seat_said_on = state.connections;
        let before = state.chosen_before.take();
        let Some(room) = here else {
            // What was said of the room being left was about your other device's seat.
            let seat = state.seats.get(&me).copied();
            if let Some(seat) = seat.filter(|s| state.leaving == Some(s.channel_id)) {
                state.leaving = None;
                let joining = state.joining;
                state.mine.heard(Some(seat), joining);
            }
            return Seat::AsSaid;
        };
        if state.here.is_some() || state.asked == here {
            return Seat::AsSaid;
        }
        if state.beside_another {
            return Seat::NotOurs;
        }
        let late = state.left == here || state.seat_may_come.is_some_and(|by| Instant::now() < by);
        if !first && !late {
            return Seat::NotOurs;
        }
        state.left = Some(room);
        state.leaving = Some(room);
        state.seats.remove(&me);
        match before {
            Some(before) if !first => state.mine.wanted = before,
            // A deafened seat doesn't show whether it's muted too: then it is.
            _ => state.mine.wanted.self_mute |= state.mine.wanted.self_deaf,
        }
        let joining = state.joining;
        state.mine.heard(None, joining);
        match first {
            true => Seat::FromBefore(room),
            false => Seat::Late(room),
        }
    }
}

/// The gateway says where this device's seat is.
pub(crate) fn seat_said(sh: &Arc<Shared>, here: Option<ChannelId>) {
    match sh.voice.said(sh.user.id, here) {
        Seat::AsSaid | Seat::NotOurs => {}
        Seat::FromBefore(_) => {
            tracing::info!("giving back the seat in a call from before this start");
        }
        Seat::Late(_) => tracing::info!("giving back the seat from a join given up on"),
    }
}

/// The server has this device in a room it isn't in: one it left (the leave failed, or a
/// seat came after it), or one it was never in since it started. Others would see you there
/// with nobody in the call, so the seat is given back.
pub(crate) fn give_up_seat(sh: &Arc<Shared>) {
    if sh.voice.seat_unwanted() {
        tokio::spawn(give_back(sh.clone()));
    }
}

/// Until the server has it, or something else settled it. If the connection is lost meanwhile,
/// the next one's word on the seat starts it again.
async fn give_back(sh: Arc<Shared>) {
    let mut wait = SETTLES_WITHIN;
    loop {
        tokio::select! {
            () = sh.cancel.cancelled() => return,
            () = tokio::time::sleep(wait) => wait = (wait * 2).min(AGAIN_LONGEST),
        }
        // In turn with joins and leaves: one pressed meanwhile settles it.
        let _turn = sh.voice.turn().lock().await;
        if !sh.voice.seat_unwanted() {
            return;
        }
        match sh.api.leave_voice().await {
            Ok(()) => {
                sh.voice.given_back(sh.user.id);
                return voice_changed(&sh);
            }
            Err(e) => tracing::warn!(error = %e, "giving back a seat failed; trying again"),
        }
    }
}

#[cfg(test)]
mod tests;
