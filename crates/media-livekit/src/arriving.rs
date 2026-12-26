//! Sound that has only just come. libwebrtc plays a track from its first packet, as loud as
//! it was sent, while whose it is reaches us through several tasks, late on a busy machine:
//! someone you muted would be heard until then. So a track is silent until our own processor
//! is on it ([`silent_until_ours`]).
//!
//! Then it mustn't stay silent, and one whose arrival we're never told of would. The SDK
//! (0.13) tells of each place in the connection and the stream in it once (`rtc_session.rs`,
//! `dispatched_streams`): a track that takes the place of one just gone, in the same stream,
//! comes without a word. So [`keep_claimed`] asks anew for sound we want that comes to
//! nobody. That means giving it back first, which must never be the end of it: whatever
//! happens meanwhile, nobody stays silent whom you didn't mute (`room_tests`).

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use livekit::prelude::*;
use livekit::webrtc::native::playout_processing::OnlyProcessed;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// How often to look for sound that comes to nobody.
const LOOK: Duration = Duration::from_millis(500);

/// How long a track may take to come before it's asked for anew; twice as long each time
/// after that, as it may only be slow.
const PATIENCE: Duration = Duration::from_secs(1);

/// The most times that doubles.
const DOUBLINGS: u32 = 5;

/// So many looks in a row must find sound that is nobody's, before one is asked for anew:
/// some always is as a voice comes or goes.
const FOR_SURE: u32 = 3;

/// Between giving a track back and asking for it anew: long enough for the connection to be
/// without it, or it would come without a word again.
const UNTIL_GONE: Duration = Duration::from_secs(1);

/// From now on no track plays without a processor of ours, in any call: it's never undone,
/// so there's no gap as a call ends or another begins. Only calls play through libwebrtc.
pub(crate) fn silent_until_ours() {
    static HELD: OnceLock<OnlyProcessed> = OnceLock::new();
    HELD.get_or_init(OnlyProcessed::new);
}

/// Passes on what happens in a room, and takes our processor off a sound the moment it's
/// gone. Another may get its place in the connection before anyone has read of either, and
/// would play as loud as the one before it: someone you muted too. See [`Places`].
pub(crate) fn silent_once_gone(
    mut events: mpsc::UnboundedReceiver<RoomEvent>,
) -> mpsc::UnboundedReceiver<RoomEvent> {
    let (pass_on, passed_on) = mpsc::unbounded_channel();
    yapp_client_core::spawning::spawn(async move {
        let mut places = Places::default();
        while let Some(event) = events.recv().await {
            match &event {
                RoomEvent::TrackSubscribed {
                    track, publication, ..
                } => places.came(track, publication),
                RoomEvent::TrackUnsubscribed {
                    track, publication, ..
                } => places.gone(track, publication),
                RoomEvent::Disconnected { .. } => places = Places::default(),
                _ => {}
            }
            if pass_on.send(event).is_err() {
                return;
            }
        }
    });
    passed_on
}

/// Who has which place in the connection, by the id of libwebrtc's track, which stays the
/// place's own.
///
/// The media server says by one way who left, and by another who comes. So the word that
/// someone left may be the last to arrive, when their place is another's already. It ends
/// what's in the place all the same: the SDK (0.13) disables the track. Who has the place now
/// would be there, and wanted, and silent (or black) for good.
#[derive(Default)]
struct Places(HashMap<String, (RemoteTrack, RemoteTrackPublication)>);

impl Places {
    fn came(&mut self, track: &RemoteTrack, publication: &RemoteTrackPublication) {
        let now = (track.clone(), publication.clone());
        let before = self.0.insert(place(track), now);
        if before.is_some_and(|(_, before)| before.sid() != publication.sid()) {
            // Its processor is for the one before, who is gone without a word so far.
            unprocessed(track);
            // That word may have been acted on already.
            open(track, publication);
        }
    }

    fn gone(&mut self, track: &RemoteTrack, publication: &RemoteTrackPublication) {
        let place = place(track);
        match self.0.get(&place) {
            Some((now, theirs)) if theirs.sid() != publication.sid() => open(now, theirs),
            _ => {
                self.0.remove(&place);
                unprocessed(track);
            }
        }
    }
}

fn place(track: &RemoteTrack) -> String {
    match track {
        RemoteTrack::Audio(track) => track.rtc_track().id(),
        RemoteTrack::Video(track) => track.rtc_track().id(),
    }
}

fn unprocessed(track: &RemoteTrack) {
    if let RemoteTrack::Audio(track) = track {
        track.rtc_track().clear_playout_processor();
    }
}

/// Undoes what the SDK did to `track` for another. One that isn't wanted stays closed:
/// [`crate::asides`] closes what isn't meant for you, once it's wanted no more. So that's
/// looked at again after, in case it came in between.
fn open(track: &RemoteTrack, publication: &RemoteTrackPublication) {
    if publication.is_desired() {
        track.enable();
        if !publication.is_desired() {
            track.disable();
        }
    }
}

/// How many frames were kept silent so far, in this process.
pub(crate) fn silenced() -> u64 {
    OnlyProcessed::silenced()
}

/// A sound in the room, as far as the SDK tells.
pub(crate) trait Sound {
    fn sid(&self) -> TrackSid;
    /// It has come: a track is attached. The SDK attaches one that comes late even if it was
    /// given back meanwhile.
    fn is_here(&self) -> bool;
    /// It was asked for last, and not given back.
    fn is_desired(&self) -> bool;
    fn is_muted(&self) -> bool;
    fn set_subscribed(&self, subscribed: bool);
}

impl Sound for RemoteTrackPublication {
    fn sid(&self) -> TrackSid {
        self.sid()
    }

    fn is_here(&self) -> bool {
        self.is_subscribed()
    }

    fn is_desired(&self) -> bool {
        self.is_desired()
    }

    fn is_muted(&self) -> bool {
        self.is_muted()
    }

    fn set_subscribed(&self, subscribed: bool) {
        self.set_subscribed(subscribed);
    }
}

/// The sound in `room` that `is_wanted`; `None` while reconnecting, when nothing can be asked
/// for.
pub(crate) fn wanted(
    room: &Room,
    is_wanted: impl Fn(&RemoteParticipant, &RemoteTrackPublication) -> bool,
) -> Option<Vec<RemoteTrackPublication>> {
    if room.connection_state() != ConnectionState::Connected {
        return None;
    }
    let mut sounds = Vec::new();
    for person in room.remote_participants().into_values() {
        let tracks = person.track_publications().into_values();
        sounds.extend(
            tracks.filter(|track| track.kind() == TrackKind::Audio && is_wanted(&person, track)),
        );
    }
    Some(sounds)
}

/// Looks after the `sounds` we want until aborted, so that each is heard: asks anew for one
/// that comes and that nobody was told of. `silenced` says how much was kept silent so far.
pub(crate) async fn keep_claimed<S: Sound>(
    sounds: impl Fn() -> Option<Vec<S>>,
    silenced: impl Fn() -> u64,
) {
    let mut watch = Watch::new(silenced());
    loop {
        tokio::time::sleep(LOOK).await;
        // Nothing is forgotten meanwhile: what was given back is still to be asked for.
        if let Some(sounds) = sounds() {
            watch.look(Instant::now(), &sounds, silenced());
        }
    }
}

/// Gives back what doesn't come, and asks for it again. Each look goes by how things stand
/// then, not by what the last one meant to do: so whatever goes wrong in between, a sound we
/// want is asked for again and again until it's here.
#[derive(Debug)]
struct Watch {
    /// What hasn't come: since when it stands as it does, and how often it was given back.
    missing: HashMap<TrackSid, (Instant, u32)>,
    silenced: u64,
    /// Looks in a row that found more sound kept silent.
    unclaimed: u32,
}

impl Watch {
    fn new(silenced: u64) -> Self {
        Watch {
            missing: HashMap::new(),
            silenced,
            unclaimed: 0,
        }
    }

    fn look(&mut self, now: Instant, sounds: &[impl Sound], silenced: u64) {
        self.unclaimed = match silenced > self.silenced {
            true => self.unclaimed + 1,
            false => 0,
        };
        self.silenced = silenced;
        self.missing
            .retain(|sid, _| sounds.iter().any(|sound| sound.sid() == *sid));
        for sound in sounds {
            self.look_at(sound, now);
        }
    }

    fn look_at(&mut self, sound: &impl Sound, now: Instant) {
        let (desired, here) = (sound.is_desired(), sound.is_here());
        if desired && here {
            // Once more if it was given back: that may have reached the server last.
            if self.missing.remove(&sound.sid()).is_some_and(|m| m.1 > 0) {
                sound.set_subscribed(true);
            }
            return;
        }
        let (since, times) = self.missing.entry(sound.sid()).or_insert((now, 0));
        if desired && sound.is_muted() {
            // Nothing is sent, so there's nothing to wait for yet.
            *since = now;
            return;
        }
        let waited = now.saturating_duration_since(*since);
        let give_back = if desired {
            // One that was never given back may just be slow, so then only if sound comes
            // that is nobody's.
            let is_lost = *times > 0 || self.unclaimed >= FOR_SURE;
            is_lost && waited >= PATIENCE * 2_u32.pow(*times)
        } else {
            // It came after all, but the server has stopped sending it.
            here
        };
        if give_back {
            tracing::warn!(track = %sound.sid(), "sound that we weren't told of in time: asking anew");
            sound.set_subscribed(false);
            (*since, *times) = (now, (*times + 1).min(DOUBLINGS));
        } else if !desired && waited >= UNTIL_GONE {
            sound.set_subscribed(true);
            (*since, *times) = (now, (*times).max(1));
        }
    }
}

/// For tests: what's played of a voice, frame by frame, from the moment our processor is on
/// it.
#[cfg(test)]
pub(crate) mod witness {
    use std::sync::{Arc, Mutex};

    use livekit::webrtc::native::playout_processing::PlayoutProcessor;

    use super::*;

    /// One frame of the first channel, as it came and as it was played.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct Frame {
        pub(crate) came: Vec<i16>,
        pub(crate) played: Vec<i16>,
    }

    /// Notes the frames that aren't silent as they come.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct Witness(Arc<Mutex<Vec<Frame>>>);

    impl Witness {
        pub(crate) fn frames(&self) -> Vec<Frame> {
            self.0.lock().unwrap().clone()
        }

        pub(crate) fn over(
            &self,
            processor: Box<dyn PlayoutProcessor>,
        ) -> Box<dyn PlayoutProcessor> {
            let by = self.clone();
            Box::new(Seen { processor, by })
        }

        /// All of it was played at `percent` of how it came, at most.
        pub(crate) fn was_never_louder_than(&self, percent: u32) {
            for (n, frame) in self.frames().iter().enumerate() {
                let [came, played] = [&frame.came, &frame.played].map(|f| u32::from(loudest(f)));
                let most = came * percent / 100 + 1;
                assert!(
                    played <= most,
                    "frame {n} came at {came}, played at {played}"
                );
            }
        }
    }

    struct Seen {
        processor: Box<dyn PlayoutProcessor>,
        by: Witness,
    }

    impl PlayoutProcessor for Seen {
        fn process(&mut self, rate: i32, channels: usize, samples: &mut [i16]) {
            let first = |samples: &[i16]| -> Vec<i16> {
                samples.iter().step_by(channels.max(1)).copied().collect()
            };
            let came = first(samples);
            self.processor.process(rate, channels, samples);
            if loudest(&came) > 100 {
                let played = first(samples);
                self.by.0.lock().unwrap().push(Frame { came, played });
            }
        }
    }

    /// `track` goes and comes back without a word of it: its sound comes, and nobody is told.
    /// That happens if the media server hears of both at once; 5 ms apart, and we're told. So
    /// here it never hears that the track was given back, which comes to the same: the sound
    /// goes on, and to the SDK it's gone.
    pub(crate) async fn comes_without_a_word(track: &RemoteTrackPublication) {
        unsaid(track, false);
        track.set_subscribed(true);
        let before = OnlyProcessed::silenced();
        let goes_on = async {
            while OnlyProcessed::silenced() < before + GOES_ON {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let in_time = tokio::time::timeout(Duration::from_secs(20), goes_on).await;
        in_time.expect("it never came without a word");
    }

    /// Frames of 10 ms: more than still come of a track the server has stopped sending.
    const GOES_ON: u64 = 50;

    /// To the SDK `track` is `wanted` or not from now on, and the media server never hears
    /// of it: it's told in a task of its own, and this one's runtime never runs.
    pub(crate) fn unsaid(track: &RemoteTrackPublication, wanted: bool) {
        let never_runs = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        {
            let _within = never_runs.enter();
            track.set_subscribed(wanted);
        }
        never_runs.shutdown_background();
    }

    pub(crate) fn loudest(samples: &[i16]) -> u16 {
        samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
    }
}

#[cfg(test)]
mod room_tests;
