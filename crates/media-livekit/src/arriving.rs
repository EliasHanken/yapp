//! Sound that has only just come. libwebrtc plays a track from its first packet, as loud as
//! it was sent, while whose it is reaches us through several tasks, late on a busy machine:
//! someone you muted would be heard until then. So a track is silent until our own processor
//! is on it ([`silent_until_ours`]).
//!
//! Then it mustn't stay silent, and one whose arrival we're never told of would. The SDK
//! (0.13) tells of each place in the connection and the stream in it once (`rtc_session.rs`,
//! `dispatched_streams`): a track that takes the place of one just gone, in the same stream,
//! comes without a word. So [`keep_claimed`] asks anew for sound we want that comes to
//! nobody.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use livekit::prelude::*;
use livekit::webrtc::native::playout_processing::OnlyProcessed;
use tokio::time::Instant;

/// How often to look for sound that comes to nobody.
const LOOK: Duration = Duration::from_millis(500);

/// How long a track may take to come before it's asked for anew; twice as long each time
/// after that, as it may only be slow.
const PATIENCE: Duration = Duration::from_secs(1);

/// The most times that doubles.
const DOUBLINGS: u32 = 5;

/// Between giving a track back and asking for it anew: long enough for the connection to be
/// without it, or it would come without a word again.
const UNTIL_GONE: Duration = Duration::from_secs(1);

/// From now on no track plays without a processor of ours, in any call: it's never undone,
/// so there's no gap as a call ends or another begins. Only calls play through libwebrtc.
pub(crate) fn silent_until_ours() {
    static HELD: OnceLock<OnlyProcessed> = OnceLock::new();
    HELD.get_or_init(OnlyProcessed::new);
}

/// Asks anew for each sound in `room` that `is_wanted`, comes, and nobody was told of; until
/// aborted.
pub(crate) async fn keep_claimed(
    room: Arc<Room>,
    is_wanted: impl Fn(&RemoteParticipant, &RemoteTrackPublication) -> bool,
) {
    let mut missing = Missing::default();
    let mut silenced = OnlyProcessed::silenced();
    loop {
        tokio::time::sleep(LOOK).await;
        let before = std::mem::replace(&mut silenced, OnlyProcessed::silenced());
        let not_here = not_here(&room, &is_wanted);
        let sids = not_here.iter().map(RemoteTrackPublication::sid).collect();
        let overdue = missing.look(Instant::now(), sids, silenced > before);
        if overdue.is_empty() {
            continue;
        }
        tracing::warn!(tracks = ?overdue, "sound comes that we weren't told of: asking anew");
        let is_overdue = |track: &&RemoteTrackPublication| overdue.contains(&track.sid());
        for track in not_here.iter().filter(is_overdue) {
            track.set_subscribed(false);
        }
        tokio::time::sleep(UNTIL_GONE).await;
        // As it is by then: it may have gone, or not be wanted any more.
        for track in self::not_here(&room, &is_wanted).iter().filter(is_overdue) {
            track.set_subscribed(true);
        }
    }
}

/// The sound in `room` that `is_wanted` and hasn't come, as far as we were told.
fn not_here(
    room: &Room,
    is_wanted: impl Fn(&RemoteParticipant, &RemoteTrackPublication) -> bool,
) -> Vec<RemoteTrackPublication> {
    // While reconnecting, nothing is.
    if room.connection_state() != ConnectionState::Connected {
        return Vec::new();
    }
    let mut not_here = Vec::new();
    for person in room.remote_participants().values() {
        let tracks = person.track_publications().into_values();
        not_here.extend(tracks.filter(|track| !track.is_subscribed() && is_wanted(person, track)));
    }
    not_here
}

/// What hasn't come, since when, and how often it was asked for anew.
#[derive(Debug, Default)]
struct Missing(HashMap<TrackSid, (Instant, u32)>);

impl Missing {
    /// `not_here` hasn't come by `now`; gives back what to ask for anew. At first that's only
    /// if sound comes that nobody was told of (`unclaimed`): else it isn't sent yet, as
    /// someone's who is muted. One we gave back is asked for until it comes.
    fn look(&mut self, now: Instant, not_here: Vec<TrackSid>, unclaimed: bool) -> Vec<TrackSid> {
        self.0.retain(|sid, _| not_here.contains(sid));
        let mut overdue = Vec::new();
        for sid in not_here {
            let (since, asked) = self.0.entry(sid.clone()).or_insert((now, 0));
            if (unclaimed || *asked > 0) && now - *since >= PATIENCE * 2_u32.pow(*asked) {
                *since = now + UNTIL_GONE;
                *asked = (*asked + 1).min(DOUBLINGS);
                overdue.push(sid);
            }
        }
        overdue
    }
}

/// For tests: what's played of a voice, frame by frame, from the moment our processor is on
/// it.
#[cfg(test)]
pub(crate) mod witness {
    use std::sync::Mutex;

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
    /// Going and coming are told to the media server apart: at times the second gets there
    /// first, and nothing comes. That's another matter, so then it's done over.
    pub(crate) async fn comes_without_a_word(track: &RemoteTrackPublication) {
        for _ in 0..10 {
            track.set_subscribed(false);
            track.set_subscribed(true);
            // What came before goes on for a moment, and that comes to nobody too.
            tokio::time::sleep(LOOK).await;
            let before = OnlyProcessed::silenced();
            tokio::time::sleep(LOOK / 5).await;
            if !track.is_subscribed() && OnlyProcessed::silenced() > before {
                return;
            }
            track.set_subscribed(true);
            tokio::time::sleep(LOOK).await;
        }
        panic!("it never came without a word");
    }

    pub(crate) fn loudest(samples: &[i16]) -> u16 {
        samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sid(n: usize) -> TrackSid {
        format!("TR_{n}").try_into().unwrap()
    }

    /// Looks every [`LOOK`] for `long`; gives back when `what` was asked for anew.
    fn asked_anew(what: &TrackSid, unclaimed: bool, long: Duration) -> Vec<Duration> {
        let (began, mut missing) = (Instant::now(), Missing::default());
        let mut asked = Vec::new();
        let mut at = Duration::ZERO;
        while at < long {
            if !missing
                .look(began + at, vec![what.clone()], unclaimed)
                .is_empty()
            {
                asked.push(at);
                at += UNTIL_GONE;
            }
            at += LOOK;
        }
        asked
    }

    #[test]
    fn sound_that_comes_to_nobody_is_asked_for_anew_soon_and_then_less_and_less_often() {
        let asked = asked_anew(&sid(1), true, Duration::from_secs(300));
        assert_eq!(asked[0], PATIENCE);
        let gaps: Vec<_> = asked.windows(2).map(|two| two[1] - two[0]).collect();
        assert!(gaps.is_sorted(), "{gaps:?}");
        let most = PATIENCE * 2_u32.pow(DOUBLINGS) + UNTIL_GONE + LOOK;
        assert!(
            gaps.iter().all(|gap| *gap <= most),
            "and never gives up: {gaps:?}"
        );
        assert!(asked.len() < 15, "{asked:?}");
    }

    #[test]
    fn one_that_isnt_sent_yet_is_waited_for() {
        assert!(asked_anew(&sid(1), false, Duration::from_secs(300)).is_empty());
    }

    /// Giving a track back and asking for it are two messages, and the second may get lost or
    /// come first: then no sound comes at all.
    #[test]
    fn one_that_was_asked_for_anew_is_asked_for_until_it_comes() {
        let (now, mut missing) = (Instant::now(), Missing::default());
        assert!(missing.look(now, vec![sid(1)], true).is_empty());
        let mut at = now + PATIENCE;
        assert_eq!(missing.look(at, vec![sid(1)], true), [sid(1)]);
        at += UNTIL_GONE + PATIENCE * 2;
        assert_eq!(missing.look(at, vec![sid(1)], false), [sid(1)]);
        at += UNTIL_GONE + PATIENCE * 4;
        assert!(missing.look(at, vec![], false).is_empty(), "it came");
        at += PATIENCE * 64;
        assert!(missing.look(at, vec![sid(1)], false).is_empty(), "as new");
    }

    #[test]
    fn one_that_came_is_forgotten() {
        let (now, mut missing) = (Instant::now(), Missing::default());
        assert!(missing.look(now, vec![sid(1)], true).is_empty());
        assert!(missing.look(now + PATIENCE, vec![sid(2)], true).is_empty());
        let again = missing.look(now + PATIENCE * 2, vec![sid(1), sid(2)], true);
        assert_eq!(again, [sid(2)], "the first is new again");
    }
}
