//! Your microphone in one call: sent or muted as you last chose, whatever happens to the
//! connection.
//!
//! After a full reconnect the SDK publishes every track anew, under a new publication, and
//! the one from before does nothing any more. So nothing here goes by a publication: the
//! track itself is muted, which the SDK tells whichever publication carries it then.
//!
//! The SDK tries once to publish it anew; if that fails, the track is out of the room and
//! nobody hears you. [`Microphone::keep`] then brings it back, and says how that goes
//! ([`CallEvent::Microphone`]). If you may not speak any more, it isn't lost: there's
//! nothing to try until you may again ([`Microphone::rights_changed`]).
//!
//! A track can also be in the room as far as the SDK knows, and not as far as the media
//! server does. So after each reconnect, [`reception`] looks whether the server receives
//! it; one that isn't goes out, and is brought back the same way.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use livekit::prelude::*;
use tokio::sync::Notify;
use tokio::time::Instant;
use yapp_client_core::call::{CallEvent, CallEvents, MicrophoneState};

use super::microphone_publish_options;
use super::reception::{self, Numbers, Reception};
use crate::taking_out::take_out;

/// The waits before each try to bring the microphone back.
const WAITS: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// No new try after this long: one the server doesn't answer takes the SDK 10 s alone, and
/// you should soon hear that it's no use, and can try again yourself.
const TRYING: Duration = Duration::from_secs(10);

/// Cheap to clone.
#[derive(Clone)]
pub(super) struct Microphone {
    track: LocalAudioTrack,
    /// Whether it should send, as last applied. Held while carrying that out, so nothing
    /// that finishes late can undo a mute.
    sending: Arc<Mutex<bool>>,
    /// How often the right to speak was taken away: a track published meanwhile is dead.
    silenced: Arc<AtomicU64>,
    /// Asks [`Microphone::keep`] to look whether it's still in the room.
    look: Arc<Notify>,
    /// Muted when it was looked at, so whether the server receives it is still to be seen.
    unseen: Arc<AtomicBool>,
    /// See [`reception::watch`].
    unanswered: Arc<AtomicU32>,
    /// The server was sent it without being told of it, and still holds what came: see
    /// [`Microphone::publish`].
    held: Arc<AtomicBool>,
}

impl Microphone {
    /// `track`, muted from here on unless it's to `send`.
    pub(super) fn new(track: LocalAudioTrack, send: bool) -> Self {
        let microphone = Microphone {
            track,
            sending: Arc::new(Mutex::new(send)),
            silenced: Arc::default(),
            look: Arc::default(),
            unseen: Arc::default(),
            unanswered: Arc::default(),
            held: Arc::default(),
        };
        microphone.send(send);
        microphone
    }

    #[cfg(test)]
    pub(super) fn track(&self) -> &LocalAudioTrack {
        &self.track
    }

    pub(super) fn send(&self, send: bool) {
        self.with_sending(|sending| {
            *sending = send;
            self.carry_out(send);
        });
        if send && self.unseen.swap(false, Ordering::SeqCst) {
            self.look();
        }
    }

    /// Runs `f` with whether it should send, which doesn't change meanwhile.
    pub(super) fn with_sending<R>(&self, f: impl FnOnce(&mut bool) -> R) -> R {
        f(&mut self.sending.lock().unwrap_or_else(|p| p.into_inner()))
    }

    fn carry_out(&self, send: bool) {
        if send {
            self.track.unmute();
        } else {
            self.track.mute();
            // Muting a muted track does nothing, and publishing may have enabled this one
            // just as it was muted.
            self.track.disable();
        }
    }

    /// It was published anew: it sends only if it should by now.
    pub(super) fn republished(&self) {
        self.with_sending(|sending| self.carry_out(*sending));
    }

    /// A reconnect is over: say so if it left the microphone out of `room`, and have it
    /// brought back.
    pub(super) fn reconnected(&self, room: &Room, events: &CallEvents) {
        if standing(room) == Standing::Missing {
            tracing::warn!("the microphone isn't in the room after a reconnect");
            events.send(CallEvent::Microphone(MicrophoneState::GettingBack));
        }
        self.look();
    }

    /// What you may send changed: whether you `may_speak`, as it was said then. By now it
    /// may have changed again, but a track you might not send for a moment is out of the
    /// room by the server's doing. The SDK (0.13) still counts it as published: it goes
    /// here too, so it's published again once you may.
    pub(super) async fn rights_changed(&self, room: &Room, may_speak: bool) {
        if !may_speak {
            // Before looking what's published: `publish` looks at this after publishing,
            // so one of the two finds the track.
            self.silenced.fetch_add(1, Ordering::SeqCst);
            self.take_out(room).await;
        }
        self.look();
    }

    /// Look whether it's in the room, and bring it back if not.
    pub(super) fn look(&self) {
        self.look.notify_one();
    }

    /// Brings the microphone back into `room` whenever it's asked to look and it's
    /// missing, until aborted.
    pub(super) async fn keep(self, room: Arc<Room>, events: CallEvents) {
        loop {
            self.look.notified().await;
            let found = bring_back(
                || self.stands(&room),
                || self.publish(&room),
                |state| events.send(CallEvent::Microphone(state)),
            );
            found.await;
        }
    }

    /// How it stands with `room`, going by what the server receives. One it doesn't is
    /// taken out: then nobody hears you, as the app says, until it's published again.
    async fn stands(&self, room: &Room) -> Standing {
        if standing(room) != Standing::InTheRoom {
            self.unanswered.store(0, Ordering::SeqCst);
            return standing(room);
        }
        let sent = || async {
            let stats = room.get_stats().await.ok()?;
            let there = standing(room) == Standing::InTheRoom;
            there.then(|| Numbers::of(&stats.publisher_stats))
        };
        match reception::watch(sent, &self.unanswered).await {
            Reception::Received => {}
            Reception::Unknown => self.unseen.store(true, Ordering::SeqCst),
            Reception::NotReceived => {
                tracing::warn!("the media server doesn't receive the microphone");
                self.held.store(true, Ordering::SeqCst);
                self.take_out(room).await;
            }
        }
        standing(room)
    }

    async fn take_out(&self, room: &Room) {
        let me = room.local_participant();
        for (sid, publication) in &me.track_publications() {
            if publication.source() == TrackSource::Microphone {
                take_out(&me, sid).await;
            }
        }
    }

    /// Publish it. LiveKit keeps a stream it wasn't told of, and gives it to the next
    /// track announced under the same name: that one is in the room and as silent as
    /// before. So after such a stream, a first publication takes it and goes out with it.
    async fn publish(&self, room: &Room) {
        if self.held.load(Ordering::SeqCst) {
            self.publish_once(room).await;
            if standing(room) != Standing::InTheRoom {
                return;
            }
            self.held.store(false, Ordering::SeqCst);
            self.take_out(room).await;
        }
        if standing(room) == Standing::Missing {
            self.publish_once(room).await;
        }
    }

    async fn publish_once(&self, room: &Room) {
        let me = room.local_participant();
        let session = me.sid();
        let silenced = self.silenced.load(Ordering::SeqCst);
        let track = LocalTrack::Audio(self.track.clone());
        let published = me.publish_track(track, microphone_publish_options()).await;
        self.republished();
        match published {
            // A full reconnect came in between: the server may know nothing of it.
            Ok(publication) if me.sid() != session => {
                tracing::debug!("reconnected while publishing the microphone");
                take_out(&me, &publication.sid()).await;
            }
            // If you may again already, it's missing, and published once more.
            Ok(publication) if self.silenced.load(Ordering::SeqCst) != silenced => {
                tracing::debug!("the right to speak was taken away while publishing");
                take_out(&me, &publication.sid()).await;
            }
            Ok(_) => tracing::info!("the microphone is back in the room"),
            Err(e) => tracing::warn!(error = %e, "couldn't publish the microphone again"),
        }
    }
}

/// How the microphone stands with the room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    InTheRoom,
    Missing,
    /// You may not speak here now.
    NotAllowed,
    /// Reconnecting, or over: the reconnect's end says to look again.
    Away,
}

pub(super) fn standing(room: &Room) -> Standing {
    let me = room.local_participant();
    let published =
        (me.track_publications().values()).any(|p| p.source() == TrackSource::Microphone);
    if room.connection_state() != ConnectionState::Connected {
        Standing::Away
    } else if published {
        Standing::InTheRoom
    } else if allowed(&me) {
        Standing::Missing
    } else {
        Standing::NotAllowed
    }
}

/// Whether the server lets `me` speak here, as far as it said.
pub(super) fn allowed(me: &LocalParticipant) -> bool {
    me.permission().is_none_or(|may| {
        let sources = may.can_publish_sources().map(TrackSource::from);
        may_speak(may.can_publish, sources)
    })
}

/// Whether someone may send a microphone who may publish at all, or not, and `sources`;
/// none named: all of them.
pub(super) fn may_speak(can_publish: bool, sources: impl Iterator<Item = TrackSource>) -> bool {
    let mut sources = sources.peekable();
    can_publish && (sources.peek().is_none() || sources.any(|s| s == TrackSource::Microphone))
}

/// Publish the microphone until `standing` finds it in the room or there's no use, a try
/// after each of [`WAITS`] for as long as [`TRYING`], and `say` how it goes.
async fn bring_back<S: Future<Output = Standing>, P: Future<Output = ()>>(
    standing: impl Fn() -> S,
    publish: impl Fn() -> P,
    say: impl Fn(MicrophoneState),
) {
    let mut found = standing().await;
    let started = Instant::now();
    let mut waits = WAITS.into_iter();
    while found == Standing::Missing
        && started.elapsed() < TRYING
        && let Some(wait) = waits.next()
    {
        say(MicrophoneState::GettingBack);
        tokio::time::sleep(wait).await;
        // Another reconnect, or a right to speak taken away, may have come meanwhile.
        found = standing().await;
        if found == Standing::Missing {
            publish().await;
            found = standing().await;
        }
    }
    match found {
        Standing::InTheRoom => say(MicrophoneState::InTheCall),
        Standing::NotAllowed => say(MicrophoneState::NotAllowed),
        Standing::Missing => say(MicrophoneState::Lost),
        Standing::Away => {}
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// What is said, and how often it's published, while `standing` goes from one try to
    /// the next.
    async fn goes(standing: impl Fn(usize) -> Standing) -> (Vec<MicrophoneState>, usize) {
        let (tries, said) = (Cell::new(0), RefCell::new(Vec::new()));
        bring_back(
            || std::future::ready(standing(tries.get())),
            || {
                tries.set(tries.get() + 1);
                std::future::ready(())
            },
            |state| said.borrow_mut().push(state),
        )
        .await;
        let mut said = said.into_inner();
        said.dedup();
        (said, tries.get())
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_microphone_is_tried_a_few_times_and_then_said_to_be_lost() {
        use MicrophoneState::{GettingBack, InTheCall, Lost};
        let back_on_the_third = |tries| match tries {
            3 => Standing::InTheRoom,
            _ => Standing::Missing,
        };
        assert_eq!(
            goes(back_on_the_third).await,
            (vec![GettingBack, InTheCall], 3)
        );
        let never = |_| Standing::Missing;
        assert_eq!(goes(never).await, (vec![GettingBack, Lost], WAITS.len()));
        assert_eq!(goes(|_| Standing::InTheRoom).await, (vec![InTheCall], 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_that_doesnt_answer_isnt_waited_for_long() {
        let (from, said) = (Instant::now(), RefCell::new(Vec::new()));
        bring_back(
            || std::future::ready(Standing::Missing),
            || tokio::time::sleep(Duration::from_secs(10)),
            |state| said.borrow_mut().push(state),
        )
        .await;
        assert_eq!(said.into_inner().last(), Some(&MicrophoneState::Lost));
        assert!(
            from.elapsed() <= Duration::from_secs(20),
            "{:?}",
            from.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_right_to_speak_taken_away_isnt_tried_against() {
        use MicrophoneState::{GettingBack, NotAllowed};
        assert_eq!(goes(|_| Standing::NotAllowed).await, (vec![NotAllowed], 0));
        let after_a_try = |tries| match tries {
            0 => Standing::Missing,
            _ => Standing::NotAllowed,
        };
        assert_eq!(goes(after_a_try).await, (vec![GettingBack, NotAllowed], 1));
    }

    #[tokio::test(start_paused = true)]
    async fn while_reconnecting_it_waits_for_the_end() {
        assert_eq!(goes(|_| Standing::Away).await, (vec![], 0));
    }

    #[test]
    fn who_may_speak() {
        use TrackSource::{Camera, Microphone};
        let may = |can_publish, sources: &[_]| may_speak(can_publish, sources.iter().copied());
        assert!(may(true, &[]));
        assert!(may(true, &[Camera, Microphone]));
        assert!(!may(true, &[Camera]), "a camera only");
        assert!(!may(false, &[]));
    }
}
