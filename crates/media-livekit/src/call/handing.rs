//! Who is handed what you say: the room, or those you talk aside to.
//!
//! Every track of your microphone gets the same sound, and libwebrtc looks whether a track is
//! muted only as it encodes. On a busy computer that's late, and until then the sound waits.
//! So a mute can't keep what you say aside from the room: opened again, the room's track
//! would send what still waits in it. Nor does a list keep it from whoever comes on it later,
//! as it still waits in the track for a few.
//!
//! A sender that's stopped isn't handed anything, and nothing waits in it once stopping it is
//! done ([`RtpSender::set_active`]). So:
//!
//! - What's for a few is let by only while the room's sender is stopped, and every direct
//!   connection's ([`Handed::Few`]).
//! - The room is handed what you say only once that last piece isn't on its way to the
//!   senders any more ([`Gate::are_handed_on`]) and they were emptied since.
//! - Someone new gets the track for a few only once that was emptied too ([`Handed::Room`]).
//!
//! That's one state, and only [`Microphone::hand_over`] changes it, one step after the other,
//! whether or not the room has a track of yours right now. A direct connection that begins
//! meanwhile starts as the others are ([`Direct::set_active`]).
//! Whoever wants what isn't so yet gets silence. Stopping takes as long as the encoder is
//! behind, and libwebrtc has everyone else wait with it: it's done on a thread that may, and
//! until then your key and your mute change the gate alone.

use std::time::{Duration, Instant};

use livekit::track::LocalAudioTrack;
use livekit::webrtc::rtp_sender::RtpSender;

use super::microphone::Microphone;
use crate::direct::Direct;

/// A step that takes longer has failed as far as you're told: nobody hears you aside. What
/// it's for comes once it's done all the same.
const LATE: Duration = Duration::from_secs(1);

/// The wait before a step that failed is tried again, and before looking again whether a piece
/// is in hand.
const AGAIN: Duration = Duration::from_millis(100);
const LOOK: Duration = Duration::from_millis(1);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Handed {
    /// The room may be, and nothing said to a few waits anywhere.
    #[default]
    Room,
    /// Nobody may be: it's changing.
    Nobody,
    /// Those you talk aside to may be. The room's sender is stopped, the one with
    /// this number: a track that's published again has another.
    Few(Option<u64>),
    /// The room may be, and in the track for a few there may still be something for those
    /// who had it.
    RoomFirst,
}

/// What's to be done next, each with the track whose sender it's about. That's asked for only
/// where it may take long.
pub(super) enum Step {
    /// The room's.
    Few(LocalAudioTrack),
    RoomFirst(LocalAudioTrack),
    /// The one for a few, if there is one.
    Room(Option<LocalAudioTrack>),
}

impl Step {
    /// Takes as long as the encoder is behind. What's so after it, unless it failed.
    fn take(self, direct: &Direct) -> Option<Handed> {
        let set = |sender: &Option<(u64, RtpSender)>, active| match sender {
            Some((_, sender)) => sender.set_active(active).is_ok(),
            None => true,
        };
        // One that's stopped already is emptied by being stopped.
        match self {
            Step::Few(usual) => {
                let usual = usual.rtc_sender();
                let number = usual.as_ref().map(|(number, _)| *number);
                (set(&usual, false) && direct.set_active(false)).then_some(Handed::Few(number))
            }
            Step::RoomFirst(usual) => {
                let usual = usual.rtc_sender();
                let emptied = set(&usual, false) && direct.set_active(false);
                let goes_on = emptied && set(&usual, true) && direct.set_active(true);
                goes_on.then_some(Handed::RoomFirst)
            }
            Step::Room(aside) => {
                let aside = aside.and_then(|aside| aside.rtc_sender());
                (set(&aside, false) && set(&aside, true)).then_some(Handed::Room)
            }
        }
    }
}

impl Microphone {
    /// Brings about who is to be handed what you say, whenever that changes, until aborted.
    pub(super) async fn hand_over(self, direct: Direct) {
        let mut fails_since: Option<Instant> = None;
        loop {
            let changed = self.is_to_hand_over();
            let Some(step) = self.next_step() else {
                changed.await;
                continue;
            };
            let begun = Instant::now();
            direct.waits(true);
            let change = async {
                // What's in hand now may be for a few, and goes to all that aren't stopped.
                let gate = self.gate();
                let pieces = gate.pieces_by_now();
                while matches!(step, Step::RoomFirst(_)) && !gate.are_handed_on(&pieces) {
                    tokio::time::sleep(LOOK).await;
                }
                let direct = direct.clone();
                let taken = tokio::task::spawn_blocking(move || step.take(&direct));
                taken.await.ok().flatten()
            };
            tokio::pin!(change);
            let after = match tokio::time::timeout(LATE, &mut change).await {
                Ok(after) => after,
                Err(_) => {
                    tracing::warn!("who is handed what you say changes late");
                    self.is_late(true);
                    change.await
                }
            };
            tracing::debug!(?after, took = ?begun.elapsed(), "who is handed what you say");
            direct.waits(false);
            match after {
                Some(_) => fails_since = None,
                None => _ = fails_since.get_or_insert(begun),
            }
            // Once may be a reconnect under way.
            self.is_late(fails_since.is_some_and(|since| since.elapsed() >= LATE));
            self.handed_over(after);
            if after.is_none() {
                tracing::warn!("couldn't change who is handed what you say");
                tokio::time::sleep(AGAIN).await;
            }
        }
    }
}

#[cfg(test)]
impl Microphone {
    /// All the steps there are to take, where nothing makes them wait.
    pub(super) fn hand_over_at_once(&self, direct: &Direct) {
        while let Some(step) = self.next_step() {
            self.handed_over(step.take(direct));
        }
    }
}

#[cfg(test)]
mod tests;
