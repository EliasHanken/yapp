//! Whether you are speaking, measured on this device rather than by the media server:
//! the server reports speakers only every few hundred milliseconds, and your own ring
//! should light as you start.
//!
//! The level is libwebrtc's own, from the microphone track's `media-source` stats
//! (`audioLevel`). It is computed on every frame sent, from the device module's capture
//! (after echo cancellation, noise suppression and gain) or the headless source alike,
//! so nothing extra runs on the audio path; reading it is one stats call on the
//! publishing connection. Two other ways were ruled out: a sink on the track gets
//! nothing from the device module (libwebrtc's `LocalAudioSource::AddSink` does
//! nothing), and the SDK doesn't expose the audio processing module's numbers.
//!
//! libwebrtc updates the level every 110 ms and caches stats for 50 ms: reading more
//! often than [`EVERY`] gains nothing. Each update is the loudest sample since the last,
//! or the last level down to a quarter if nothing since came near it (libwebrtc's
//! `voe::AudioLevel`). So a level that fell to a quarter means you stopped: that's
//! taken as silence at once, rather than waiting for it to decay below [`SPEAKING`],
//! which would add 100 to 300 ms.

use std::time::Duration;

use livekit::prelude::LocalAudioTrack;
use livekit::webrtc::stats::RtcStats;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use yapp_client_core::call::{CallEvent, CallEvents};

/// How often the level is read.
const EVERY: Duration = Duration::from_millis(50);
/// From this level up is speech: -30 dBFS, as loudest samples go. Speech after
/// automatic gain peaks well above it; a quiet room after noise suppression stays well
/// below.
const SPEAKING: f32 = 0.0316;

/// Reports [`CallEvent::YouSpeaking`] for `track` whenever it changes, until aborted.
/// A muted track isn't measured: it never speaks.
pub(crate) fn watch(track: LocalAudioTrack, events: CallEvents) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(EVERY);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let (mut voice, mut was) = (Voice::default(), None);
        loop {
            ticks.tick().await;
            let level = if track.is_muted() {
                None
            } else {
                // An error: not published yet, or the call is ending. Nothing to say.
                track.get_stats().await.ok().and_then(|stats| level(&stats))
            };
            let now = voice.hear(level);
            if now != was {
                events.send(CallEvent::YouSpeaking(now));
                was = now;
            }
        }
    })
}

/// How loud the microphone is in `stats`, from 0 to 1.
fn level(stats: &[RtcStats]) -> Option<f32> {
    stats.iter().find_map(|s| match s {
        RtcStats::MediaSource(source) if source.source.kind == "audio" => {
            Some(source.audio.audio_level as f32)
        }
        _ => None,
    })
}

/// Whether you are speaking, from one reading of the level after another.
#[derive(Debug, Default)]
struct Voice {
    /// The last level read.
    level: f32,
    /// Whether it got there by falling to a quarter or less.
    fell: bool,
}

impl Voice {
    /// Takes the level read now (`None`: there's none); returns it if that's speech.
    fn hear(&mut self, level: Option<f32>) -> Option<f32> {
        let Some(level) = level else {
            *self = Voice::default();
            return None;
        };
        // An unchanged level is the same update read again: it says what it said.
        if level != self.level {
            // libwebrtc rounds the quarter down, so four of it are at most the last.
            self.fell = level * 4.0 <= self.level;
            self.level = level;
        }
        (level >= SPEAKING && !self.fell).then_some(level)
    }
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::stats::MediaSourceStats;
    use livekit::webrtc::stats::dictionaries as d;

    use super::*;

    fn source(kind: &str, audio_level: f64) -> RtcStats {
        RtcStats::MediaSource(MediaSourceStats {
            source: d::MediaSourceStats {
                track_identifier: "mic".into(),
                kind: kind.into(),
            },
            audio: d::AudioSourceStats {
                audio_level,
                ..Default::default()
            },
            ..Default::default()
        })
    }

    #[test]
    fn the_level_is_the_microphones() {
        assert_eq!(level(&[source("audio", 0.25)]), Some(0.25));
        assert_eq!(level(&[]), None);
        assert_eq!(level(&[source("video", 0.5)]), None);
    }

    #[test]
    fn speech_is_from_minus_30_dbfs() {
        let mut voice = Voice::default();
        assert_eq!(voice.hear(Some(0.04)), Some(0.04));
        assert_eq!(voice.hear(Some(0.25)), Some(0.25));
        assert_eq!(voice.hear(Some(0.1)), Some(0.1), "quieter is still speech");
        assert_eq!(voice.hear(Some(0.02)), None, "a quiet room");
        assert_eq!(voice.hear(None), None);
    }

    #[test]
    fn a_level_fallen_to_a_quarter_is_silence_until_it_rises() {
        // libwebrtc's levels are its loudest sample over 32767; a quarter is a shift by 2.
        let of = |sample: i16| Some(f32::from(sample) / 32_767.0);
        let mut voice = Voice::default();
        assert!(voice.hear(of(8_000)).is_some());
        assert!(voice.hear(of(8_000)).is_some(), "the same reading again");
        assert_eq!(voice.hear(of(8_000 >> 2)), None, "stopped");
        assert_eq!(voice.hear(of(8_000 >> 2)), None, "the same reading again");
        assert_eq!(voice.hear(of(8_000 >> 4)), None);
        assert_eq!(voice.hear(of(3_000)), of(3_000), "speaking again");
        assert_eq!(voice.hear(of(1_500)), of(1_500), "half is a quieter voice");
    }
}
