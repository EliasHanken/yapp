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

/// Waits between giving it back again when the server couldn't be told, doubling up to the
/// longest.
const AGAIN_FIRST: Duration = Duration::from_millis(250);
const AGAIN_LONGEST: Duration = Duration::from_secs(5);

/// How long before a late seat is given back. What the server said while the connection was
/// stuck comes all at once: your other device may have the seat by now, and leaving would
/// take it from there.
const SETTLES_WITHIN: Duration = Duration::from_millis(250);

/// What the gateway's word on this device's seat means for this client.
#[derive(Debug, PartialEq, Eq)]
enum Seat {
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

    /// The server hasn't let go of the seat in `room` yet, as it says on this connection
    /// (your other device may have it since the last one), and you haven't joined since.
    fn still_to_give_back(&self, room: ChannelId) -> bool {
        let state = self.lock();
        let out = state.here.is_none() && state.joining.is_none();
        let said = state.online && state.seat_said_on == state.connections;
        out && said && state.left == Some(room)
    }
}

/// The gateway says where this device's seat is.
pub(crate) fn seat_said(sh: &Arc<Shared>, here: Option<ChannelId>) {
    let here = match sh.voice.whose_seat(sh.user.id, here) {
        Seat::AsSaid => here,
        Seat::NotOurs => None,
        Seat::FromBefore(room) => {
            tracing::info!("giving back the seat in a call from before this start");
            tokio::spawn(give_back(sh.clone(), room, Duration::ZERO));
            here
        }
        Seat::Late(room) => {
            tracing::info!("giving back the seat from a join given up on");
            tokio::spawn(give_back(sh.clone(), room, SETTLES_WITHIN));
            here
        }
    };
    sh.voice.set_here(here);
}

/// Give the seat in `room` back, `after` a while, until the server has it. If the connection
/// is lost meanwhile, the next one's word on the seat starts it again.
async fn give_back(sh: Arc<Shared>, room: ChannelId, after: Duration) {
    tokio::select! {
        () = sh.cancel.cancelled() => return,
        () = tokio::time::sleep(after) => {}
    }
    let mut again = AGAIN_FIRST;
    loop {
        // In turn with joins and leaves: one pressed meanwhile settles it.
        let turn = sh.voice.turn().lock().await;
        if !sh.voice.still_to_give_back(room) {
            return;
        }
        match sh.api.leave_voice().await {
            Ok(()) => {
                sh.voice.left(sh.user.id);
                return voice_changed(&sh);
            }
            Err(e) => tracing::warn!(error = %e, "giving back a seat failed; trying again"),
        }
        drop(turn);
        tokio::select! {
            () = sh.cancel.cancelled() => return,
            () = tokio::time::sleep(again) => again = (again * 2).min(AGAIN_LONGEST),
        }
    }
}

#[cfg(test)]
mod tests;
