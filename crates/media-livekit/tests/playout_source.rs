//! A sound of our own in what a call plays, the hook our webrtc-sys patch adds
//! (third_party/README.md): in the factory's mixer by itself, and over a real connection
//! inside this process. No media server, and no device is opened.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peers.rs"]
mod peers;
#[path = "support/tone.rs"]
mod tone;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use livekit::webrtc::native::playout_processing::PlayoutProcessor;
use livekit::webrtc::native::playout_source::{PlayoutMix, PlayoutSource, PlayoutSourceSlot};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use livekit::webrtc::prelude::*;
use peers::{T, received};
use tone::tone_share;
use yapp_media_livekit::{Headless, SAMPLES_PER_FRAME};

/// What a [`Tone`] did, seen from outside.
#[derive(Default)]
struct Seen {
    /// The frames it was asked for.
    asked: AtomicUsize,
    dropped: AtomicBool,
}

/// A tone of `hz` for `frames`, then silence.
struct Tone {
    hz: f64,
    frames: usize,
    seen: Arc<Seen>,
}

impl Tone {
    fn new(hz: f64, frames: usize) -> (Box<Self>, Arc<Seen>) {
        let seen = Arc::<Seen>::default();
        let tone = Tone {
            hz,
            frames,
            seen: seen.clone(),
        };
        (Box::new(tone), seen)
    }
}

impl PlayoutSource for Tone {
    fn fill(&mut self, samples: &mut [i16]) -> bool {
        assert_eq!(samples.len(), SAMPLES_PER_FRAME, "10 ms, mono");
        let n = self.seen.asked.fetch_add(1, Ordering::SeqCst);
        // What's in there after the end isn't played.
        Headless::tone(self.hz)(n as u64, samples);
        n < self.frames
    }
}

impl Drop for Tone {
    fn drop(&mut self) {
        self.seen.dropped.store(true, Ordering::SeqCst);
    }
}

/// Counts how often it's asked.
struct Panics(Arc<AtomicUsize>);

impl PlayoutSource for Panics {
    fn fill(&mut self, samples: &mut [i16]) -> bool {
        self.0.fetch_add(1, Ordering::SeqCst);
        samples.fill(9_000);
        panic!("on purpose");
    }
}

/// `frames` of the mix in stereo; its left side, the right one being the same.
fn mixed(mix: &PlayoutMix, frames: usize) -> Vec<i16> {
    let mut left = Vec::new();
    for _ in 0..frames {
        for pair in mix.mix(2).as_chunks::<2>().0 {
            assert_eq!(pair[0], pair[1], "in the middle");
            left.push(pair[0]);
        }
    }
    left
}

fn silent(samples: &[i16]) -> bool {
    samples.iter().all(|s| *s == 0)
}

/// Someone is received, who says nothing.
fn with_someone() -> PlayoutMix {
    let mix = PlayoutMix::default();
    mix.set_received(true);
    mix
}

#[test]
fn a_sound_is_in_the_mix_while_it_lasts_and_silence_is_silence() {
    let mix = with_someone();
    let slot = mix.playout_source();
    assert!(silent(&mixed(&mix, 5)), "before");

    let (tone, seen) = Tone::new(440.0, 50);
    assert!(slot.set(tone));
    let heard = mixed(&mix, 50);
    assert_eq!(heard.len(), 50 * SAMPLES_PER_FRAME, "at 48 kHz, as it is");
    assert!(tone_share(&heard, 440.0) > 0.99);
    assert!(silent(&mixed(&mix, 5)), "over, though still asked");

    slot.clear();
    assert!(seen.dropped.load(Ordering::SeqCst));
    assert_eq!(seen.asked.load(Ordering::SeqCst), 55);
    assert!(silent(&mixed(&mix, 5)), "after");
}

#[test]
fn a_new_sound_takes_the_place_of_the_one_playing() {
    let mix = with_someone();
    let slot = mix.playout_source();
    let (first, gone) = Tone::new(440.0, 100);
    assert!(slot.set(first));
    mixed(&mix, 10);
    let (second, _) = Tone::new(880.0, 100);
    assert!(slot.set(second));
    assert!(gone.dropped.load(Ordering::SeqCst));
    assert!(tone_share(&mixed(&mix, 50), 880.0) > 0.99, "and no other");
}

#[test]
fn nothing_plays_while_nobody_is_received() {
    let mix = PlayoutMix::default();
    let slot = mix.playout_source();
    let (tone, seen) = Tone::new(440.0, 100);
    assert!(!slot.set(tone), "said, so that it can play elsewhere");
    assert!(seen.dropped.load(Ordering::SeqCst));
    assert!(silent(&mixed(&mix, 5)));

    // The last one leaving cuts it off: whoever comes next doesn't hear the rest.
    mix.set_received(true);
    let (tone, seen) = Tone::new(440.0, 100);
    assert!(slot.set(tone));
    mixed(&mix, 5);
    mix.set_received(false);
    assert!(seen.dropped.load(Ordering::SeqCst));
    mix.set_received(true);
    assert!(silent(&mixed(&mix, 5)));
}

#[test]
fn a_sound_that_panics_is_silent_and_asked_no_more() {
    let mix = with_someone();
    let asked = Arc::<AtomicUsize>::default();
    assert!(mix.playout_source().set(Box::new(Panics(asked.clone()))));
    assert!(silent(&mixed(&mix, 3)));
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

/// Uses the slot it was in as it goes.
struct ClearsAsItGoes(PlayoutSourceSlot);

impl PlayoutSource for ClearsAsItGoes {
    fn fill(&mut self, _: &mut [i16]) -> bool {
        false
    }
}

impl Drop for ClearsAsItGoes {
    fn drop(&mut self) {
        self.0.clear();
    }
}

#[test]
fn a_sound_may_use_the_slot_as_it_goes() {
    let (done, is_done) = std::sync::mpsc::channel();
    // On a thread of its own: it would hang.
    std::thread::spawn(move || {
        let mix = with_someone();
        let slot = mix.playout_source();
        let one = || Box::new(ClearsAsItGoes(slot.clone()));
        assert!(slot.set(one()) && slot.set(one()), "another in its place");
        slot.clear();
        assert!(slot.set(one()));
        mix.set_received(false);
        done.send(()).unwrap();
    });
    is_done.recv_timeout(T).expect("not stuck");
}

/// Two channels, one for each side; panics once it's told to.
struct LeftOnly(Arc<AtomicBool>);

impl PlayoutProcessor for LeftOnly {
    fn process(&mut self, _: i32, _: usize, _: &mut [i16]) {}

    fn spread(&mut self, _: i32, samples: &mut [i16]) -> bool {
        for i in (0..SAMPLES_PER_FRAME).rev() {
            samples[2 * i] = samples[i];
            samples[2 * i + 1] = 0;
        }
        assert!(!self.0.load(Ordering::SeqCst), "on purpose");
        true
    }
}

#[test]
fn a_voice_made_into_two_channels_is_so_in_the_mix() {
    let mix = PlayoutMix::default();
    let panics = Arc::<AtomicBool>::default();
    let (tone, _) = Tone::new(440.0, usize::MAX);
    mix.add_voice(tone, Box::new(LeftOnly(panics.clone())));
    let both = mix.mix(2);
    let of = |ear: usize| -> Vec<i16> { both[ear..].iter().step_by(2).copied().collect() };
    assert!(!silent(&of(0)) && silent(&of(1)));
    assert!(!silent(&mix.mix(1)), "one channel is never made into two");

    panics.store(true, Ordering::SeqCst);
    assert!(silent(&mix.mix(2)), "nothing half made is heard");
    assert!(!silent(&mixed(&mix, 5)), "then as it comes, on both sides");
}

/// Counts the frames of a track that are played.
struct Counts(Arc<AtomicUsize>);

impl PlayoutProcessor for Counts {
    fn process(&mut self, _: i32, _: usize, _: &mut [i16]) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// Waits until `count` has gone up by 20: 200 ms of audio.
async fn goes_on(count: &AtomicUsize) {
    let start = count.load(Ordering::SeqCst);
    let going = async {
        while count.load(Ordering::SeqCst) < start + 20 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(T, going).await.expect("goes on");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_plays_it_among_the_voices_and_only_with_someone_there() {
    let factory = PeerConnectionFactory::default();
    let slot = factory.playout_source();
    let (early, _) = Tone::new(440.0, usize::MAX);
    assert!(!slot.set(early), "nobody is there yet");

    let (tracks, peers) = received(&factory, &[660.0]).await;
    let voice = Arc::new(AtomicUsize::new(0));
    tracks[0].set_playout_processor(Box::new(Counts(voice.clone())));
    goes_on(&voice).await;
    let (tone, seen) = Tone::new(440.0, usize::MAX);
    assert!(slot.set(tone));
    goes_on(&seen.asked).await;
    goes_on(&voice).await;

    slot.clear();
    let asked = seen.asked.load(Ordering::SeqCst);
    goes_on(&voice).await;
    assert_eq!(seen.asked.load(Ordering::SeqCst), asked, "never again");

    // Everyone gone, it says so again.
    for peer in peers {
        peer.close();
    }
    let alone = async {
        loop {
            let (tone, _) = Tone::new(440.0, usize::MAX);
            if !slot.set(tone) {
                return;
            }
            slot.clear();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(T, alone)
        .await
        .expect("nobody is left");
}
