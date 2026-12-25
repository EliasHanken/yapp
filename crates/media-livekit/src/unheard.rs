//! Whose voice you asked for and don't get. Someone who keeps their microphone from you
//! looks just like that, and so does a bad connection: all that can be said is that you
//! can't hear them (docs/plans/2026-12-22-side-talk.md).
//!
//! Kept from you from the start, a voice never comes. Kept from you later, it stays as it
//! was as far as the SDK (0.13) tells, and nothing arrives any more. Someone who is only
//! quiet sends a packet now and then, and someone muted says so.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use livekit::prelude::*;
use livekit::webrtc::stats::RtcStats;
use tokio::task::JoinHandle;
use yapp_client_core::call::{CallEvent, CallEvents};

use crate::reception::in_time;
use crate::share::watch::always_heard;

const LOOK: Duration = Duration::from_secs(2);

/// A voice may take so long to come, on a bad connection too: it's asked for anew meanwhile
/// ([`crate::arriving`]).
const PATIENCE: Duration = Duration::from_secs(8);

/// How it stands with someone's voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Voice {
    /// It's here, with so many packets so far.
    Here(u64),
    /// It was asked for, and hasn't come.
    Missing,
    /// It's muted, or you've silenced them or are deafened: there's nothing to hear.
    Muted,
    /// It was given back to be asked for anew, or can't be told: that says nothing.
    Unclear,
}

/// Looks whose voices in `room` don't come while it's told to, and tells `events`.
pub(crate) struct Looking {
    room: Arc<Room>,
    events: CallEvents,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Looking {
    pub(crate) fn new(room: Arc<Room>, events: CallEvents) -> Self {
        Looking {
            room,
            events,
            task: Mutex::default(),
        }
    }

    pub(crate) fn look(&self, on: bool) {
        let mut task = self.task.lock().unwrap_or_else(PoisonError::into_inner);
        if !on {
            if let Some(task) = task.take() {
                task.abort();
            }
        } else if task.is_none() {
            let watch = watch(self.room.clone(), self.events.clone());
            *task = Some(yapp_client_core::spawning::spawn(watch));
        }
    }
}

/// Tells `events` whose voice in `room` doesn't come, as that changes, until aborted.
async fn watch(room: Arc<Room>, events: CallEvents) {
    let mut unheard = Unheard::default();
    loop {
        tokio::time::sleep(LOOK).await;
        // Reconnecting, nobody's may come.
        let voices = match room.connection_state() {
            ConnectionState::Connected => voices(&room).await,
            _ => HashMap::new(),
        };
        if let Some(who) = unheard.look(Instant::now(), &voices) {
            events.send(CallEvent::Unheard(who.into_iter().collect()));
        }
    }
}

/// Each voice you should hear, and of how many tracks the one that sends most: while one
/// takes the place of the other there are two.
pub(crate) async fn voices(room: &Room) -> HashMap<String, Voice> {
    let mut voices = HashMap::new();
    for person in room.remote_participants().into_values() {
        let tracks = person.track_publications().into_values();
        for track in tracks.filter(always_heard) {
            let now = match track.track() {
                _ if track.is_muted() => Voice::Muted,
                _ if !track.is_desired() => Voice::Unclear,
                Some(RemoteTrack::Audio(track)) if !track.is_enabled() => Voice::Muted,
                Some(RemoteTrack::Audio(track)) => {
                    packets(&track).await.map_or(Voice::Unclear, Voice::Here)
                }
                _ => Voice::Missing,
            };
            let one = voices.entry(person.identity().to_string()).or_insert(now);
            *one = match (*one, now) {
                (Voice::Here(a), Voice::Here(b)) => Voice::Here(a + b),
                (_, Voice::Here(_)) => now,
                (before, _) => before,
            };
        }
    }
    voices
}

/// How many packets of `track` arrived, if that can be told.
pub(crate) async fn packets(track: &RemoteAudioTrack) -> Option<u64> {
    let stats = in_time(track.get_stats()).await?.ok()?;
    let each = stats.iter().filter_map(|stats| match stats {
        RtcStats::InboundRtp(seen) => Some(seen.received.packets_received),
        _ => None,
    });
    Some(each.sum())
}

#[derive(Debug, Default)]
struct Unheard {
    people: HashMap<String, Heard>,
    said: BTreeSet<String>,
}

/// What came of someone's voice so far.
#[derive(Debug, Default)]
struct Heard {
    packets: u64,
    /// Nothing did since then.
    since: Option<Instant>,
}

impl Unheard {
    /// Whom you can't hear, if that changed.
    fn look(&mut self, now: Instant, voices: &HashMap<String, Voice>) -> Option<BTreeSet<String>> {
        self.people.retain(|who, _| voices.contains_key(who));
        for (who, voice) in voices {
            let heard = self.people.entry(who.clone()).or_default();
            match voice {
                Voice::Here(packets) if *packets != heard.packets => {
                    heard.packets = *packets;
                    heard.since = None;
                }
                Voice::Here(_) | Voice::Missing => {
                    heard.since.get_or_insert(now);
                }
                Voice::Muted => heard.since = None,
                Voice::Unclear => {}
            }
        }
        let long = |since: Instant| now.saturating_duration_since(since) >= PATIENCE;
        let unheard: BTreeSet<String> = (self.people.iter())
            .filter(|(_, heard)| heard.since.is_some_and(long))
            .map(|(who, _)| who.clone())
            .collect();
        (unheard != self.said).then(|| {
            self.said = unheard.clone();
            unheard
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn someone_whose_voice_doesnt_come_is_said_once_its_late_and_no_longer_once_it_does() {
        let (mut unheard, began) = (Unheard::default(), Instant::now());
        let mut look = |s: u64, ada: Voice| {
            // Bo is quiet, and sends a little all the same.
            let voices = HashMap::from([("ada".into(), ada), ("bo".into(), Voice::Here(s + 1))]);
            let said = unheard.look(began + Duration::from_secs(s), &voices);
            said.map(|who| who.into_iter().collect::<Vec<String>>())
        };
        assert_eq!(look(0, Voice::Muted), None, "muted from the start");
        assert_eq!(look(60, Voice::Missing), None);
        // Asked for anew: it's as late as before.
        assert_eq!(look(64, Voice::Unclear), None);
        assert_eq!(look(67, Voice::Missing), None);
        assert_eq!(look(68, Voice::Missing), Some(vec!["ada".into()]));
        assert_eq!(look(69, Voice::Missing), None, "once");
        assert_eq!(look(70, Voice::Here(5)), Some(vec![]));
        // Here, and nothing comes of it any more.
        assert_eq!(look(72, Voice::Here(5)), None);
        assert_eq!(look(78, Voice::Here(5)), None);
        assert_eq!(look(80, Voice::Here(5)), Some(vec!["ada".into()]));
        assert_eq!(look(82, Voice::Here(6)), Some(vec![]));
        // You're deafened: however long that takes, it's not late.
        assert_eq!(look(84, Voice::Here(6)), None);
        assert_eq!(look(94, Voice::Muted), None);
        assert_eq!(look(96, Voice::Here(6)), None);
    }
}
