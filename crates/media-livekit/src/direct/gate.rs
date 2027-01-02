//! Lets one of the two ways someone's voice comes be heard ([`switch`](super::switch)), and
//! silences the other, as they're played.
//!
//! A gate sits in libwebrtc's playout, where [`crate::even`] does: between one stream's
//! jitter buffer and the mixer. A silenced stream is still decoded there, so its buffer
//! stays as full as it should be, and it can be heard from one frame to the next. What the
//! echo canceller takes for played is the mix, so it only ever knows of the one heard.
//!
//! Evening out comes inside the gate, and only for what is heard: a person's leveller is
//! one for both ways, and would be led astray by hearing everything twice.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use livekit::webrtc::native::playout_processing::PlayoutProcessor;

use super::pulse::QUIET;
use super::switch::{Switch, Want, Way};
use crate::headless::Hear;

/// A frame with a sample louder than this has sound in it: about -36 dB below full scale,
/// well over comfort noise and what noise suppression leaves of a room.
const LOUD: u16 = 500;

/// Gets of each frame its loudest sample as it came to the gate, whether its way is the one
/// to be heard, and its loudest sample as it left the gate.
#[cfg(test)]
pub(super) type Tap = Arc<dyn Fn(Way, u16, bool, u16) + Send + Sync>;

/// One person's voice on its two ways: shared by the gates on them and whoever turns it.
#[derive(Default)]
pub(super) struct Route {
    /// Only the playout thread takes it, so it never waits there.
    switch: Mutex<Switch>,
    /// A [`Want`].
    want: AtomicU8,
    /// Whether the direct way was the one heard, as of the last frame.
    direct: AtomicBool,
    /// Nothing is to be heard of them directly: you're deafened, or the media server
    /// doesn't have their voice. It sees to its own way itself.
    hushed: AtomicBool,
    /// The relay took over by itself, and nobody was told yet.
    took_over: AtomicBool,
    /// When the direct way last brought a beat ([`since_the_first`]), or 0. Not behind a
    /// lock: the playout thread would wait for whoever holds it.
    last_beat: AtomicU64,
    /// Is told of each frame, by way.
    #[cfg(test)]
    pub(super) tap: Mutex<Option<Tap>>,
}

impl Route {
    pub(super) fn want(&self, want: Want) {
        let want = match want {
            Want::RelayAtOnce => 0,
            Want::Relay => 1,
            Want::Direct => 2,
        };
        self.want.store(want, Ordering::SeqCst);
    }

    fn wanted(&self) -> Want {
        match self.want.load(Ordering::SeqCst) {
            2 => Want::Direct,
            1 => Want::Relay,
            _ => Want::RelayAtOnce,
        }
    }

    /// The way heard now.
    pub(super) fn hears(&self) -> Way {
        if self.direct.load(Ordering::SeqCst) {
            Way::Direct
        } else {
            Way::Relay
        }
    }

    pub(super) fn hush(&self, hushed: bool) {
        self.hushed.store(hushed, Ordering::SeqCst);
    }

    /// Whether what comes by `way` is to be heard.
    fn plays(&self, way: Way) -> bool {
        self.hears() == way && !(way == Way::Direct && self.hushed.load(Ordering::SeqCst))
    }

    /// The direct way brought a beat at `when`.
    pub(super) fn beat(&self, when: Instant) {
        self.last_beat
            .store(since_the_first(when), Ordering::SeqCst);
    }

    /// Whether the direct way still brings beats, or never brought any. The app looks at them,
    /// too ([`super::pulse`]), but on a busy computer it may be late.
    fn beats(&self) -> bool {
        // Read before the clock, as there.
        match self.last_beat.load(Ordering::SeqCst) {
            0 => true,
            last => since_the_first(Instant::now()).saturating_sub(last) < QUIET.as_micros() as u64,
        }
    }

    /// Whether the relay took over by itself since this was last asked.
    pub(super) fn took_over(&self) -> bool {
        self.took_over.swap(false, Ordering::SeqCst)
    }

    fn frame(&self, way: Way, loud: bool) {
        let mut switch = self.switch.lock().unwrap_or_else(PoisonError::into_inner);
        switch.beats(self.beats());
        let heard = switch.frame(way, loud, self.wanted());
        if heard.took_over {
            self.want(Want::RelayAtOnce);
            self.took_over.store(true, Ordering::SeqCst);
        }
        let direct = switch.hears() == Way::Direct;
        self.direct.store(direct, Ordering::SeqCst);
    }

    /// `hear`, for what comes by `way`, while that's the one heard.
    pub(super) fn ear(self: &Arc<Self>, way: Way, hear: Hear) -> Hear {
        let route = self.clone();
        Arc::new(move |who: &str, samples: &[i16]| {
            if route.plays(way) {
                hear(who, samples);
            }
        })
    }
}

/// Microseconds from the first time this was asked until `when`, and never 0.
fn since_the_first(when: Instant) -> u64 {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    let first = *FIRST.get_or_init(|| when);
    when.saturating_duration_since(first).as_micros() as u64 + 1
}

/// On the stream that comes by `way`.
pub(super) struct Gate {
    route: Arc<Route>,
    way: Way,
    /// What is done to the voice when it's heard.
    voice: Box<dyn PlayoutProcessor>,
    /// The last frame was heard.
    was: bool,
    /// This one is, be it only as it fades.
    sounds: bool,
}

impl Gate {
    /// Whose voice it lets through.
    pub(super) fn route(&self) -> Arc<Route> {
        self.route.clone()
    }

    pub(super) fn new(route: Arc<Route>, way: Way, voice: Box<dyn PlayoutProcessor>) -> Self {
        // As it is now: a stream that arrives to be heard isn't faded in, and one that
        // doesn't isn't heard for a frame first.
        let was = route.plays(way);
        Gate {
            route,
            way,
            voice,
            was,
            sounds: was,
        }
    }
}

impl PlayoutProcessor for Gate {
    fn process(&mut self, sample_rate_hz: i32, num_channels: usize, samples: &mut [i16]) {
        let came = peak(samples);
        self.route.frame(self.way, came > LOUD);
        let is = self.route.plays(self.way);
        let was = std::mem::replace(&mut self.was, is);
        self.sounds = was || is;
        if self.sounds {
            self.voice.process(sample_rate_hz, num_channels, samples);
        }
        match (was, is) {
            (true, true) => {}
            (false, false) => samples.fill(0),
            (false, true) => fade(samples, num_channels, |at| at),
            (true, false) => fade(samples, num_channels, |at| 1.0 - at),
        }
        #[cfg(test)]
        if let Some(tap) = &*self
            .route
            .tap
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            tap(self.way, came, is, peak(samples));
        }
    }

    fn spread(&mut self, sample_rate_hz: i32, samples: &mut [i16]) -> bool {
        self.sounds && self.voice.spread(sample_rate_hz, samples)
    }
}

fn peak(samples: &[i16]) -> u16 {
    samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
}

/// Turns the frame's volume over its length by `gain`, which goes from its start (0) to
/// its end (1).
fn fade(samples: &mut [i16], channels: usize, gain: impl Fn(f32) -> f32) {
    if channels == 0 {
        return;
    }
    let length = (samples.len() / channels) as f32;
    for (i, frame) in samples.chunks_mut(channels).enumerate() {
        let gain = gain(i as f32 / length);
        for sample in frame {
            // In range: the gain is between 0 and 1.
            *sample = (f32::from(*sample) * gain) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use livekit::webrtc::native::playout_source::{PlayoutMix, PlayoutSource};

    use super::*;

    /// Leaves the voice as it is, and counts the frames it was given.
    struct Counts(Arc<AtomicU8>);

    impl PlayoutProcessor for Counts {
        fn process(&mut self, _: i32, _: usize, _: &mut [i16]) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn gates(route: &Arc<Route>) -> ([Gate; 2], Arc<AtomicU8>) {
        let evened = Arc::new(AtomicU8::new(0));
        let gate = |way| Gate::new(route.clone(), way, Box::new(Counts(evened.clone())));
        ([gate(Way::Relay), gate(Way::Direct)], evened)
    }

    /// One frame of `sample` through `gate`, in stereo.
    fn plays(gate: &mut Gate, sample: i16) -> Vec<i16> {
        let mut frame = vec![sample; 960];
        gate.process(48_000, 2, &mut frame);
        frame
    }

    #[test]
    fn a_voice_with_one_way_plays_as_it_comes() {
        let route = Arc::new(Route::default());
        let ([mut relay, _], evened) = gates(&route);
        for _ in 0..3 {
            assert_eq!(plays(&mut relay, 9_000), vec![9_000; 960]);
        }
        assert_eq!(evened.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn the_spare_is_silent_and_isnt_evened_out() {
        let route = Arc::new(Route::default());
        let ([mut relay, mut direct], evened) = gates(&route);
        for _ in 0..5 {
            assert_eq!(plays(&mut direct, 9_000), vec![0; 960]);
            assert_eq!(plays(&mut relay, 9_000), vec![9_000; 960]);
        }
        assert_eq!(evened.load(Ordering::SeqCst), 5, "once a frame");
    }

    #[test]
    fn a_change_fades_from_one_into_the_other() {
        let route = Arc::new(Route::default());
        let ([mut relay, mut direct], _) = gates(&route);
        for _ in 0..20 {
            plays(&mut direct, 100);
            plays(&mut relay, 100);
        }
        route.want(Want::Direct);
        let (rising, falling) = (plays(&mut direct, 9_000), plays(&mut relay, 9_000));
        assert_eq!(rising, vec![0; 960], "it has sound: not in a pause");
        assert_eq!(falling, vec![9_000; 960]);
        // Ten quiet frames on both are a pause.
        for _ in 0..11 {
            plays(&mut direct, 100);
            plays(&mut relay, 100);
        }
        assert_eq!(route.hears(), Way::Direct);
        assert_eq!(plays(&mut direct, 9_000), vec![9_000; 960]);
        assert_eq!(plays(&mut relay, 9_000), vec![0; 960]);

        route.want(Want::RelayAtOnce);
        let direct_first = plays(&mut direct, 9_000);
        let rising = plays(&mut relay, 9_000);
        let falling = plays(&mut direct, 9_000);
        assert_eq!(direct_first, vec![9_000; 960], "until the relay plays");
        assert!(rising.is_sorted() && rising[0] == 0 && rising[959] > 8_900);
        assert!(falling.is_sorted_by(|a, b| a >= b) && falling[0] == 9_000);
        assert_eq!(rising[100], rising[101], "both ears alike");
        assert_eq!(plays(&mut direct, 9_000), vec![0; 960]);
    }

    /// Someone who never pauses nor gets loud.
    struct Hums;

    impl PlayoutSource for Hums {
        fn fill(&mut self, samples: &mut [i16]) -> bool {
            samples.fill(100);
            true
        }
    }

    /// Puts the voice all the way to the left.
    struct Left;

    impl PlayoutProcessor for Left {
        fn process(&mut self, _: i32, _: usize, _: &mut [i16]) {}

        fn spread(&mut self, _: i32, samples: &mut [i16]) -> bool {
            for i in (0..samples.len() / 2).rev() {
                samples[2 * i] = samples[i];
                samples[2 * i + 1] = 0;
            }
            true
        }
    }

    #[test]
    fn a_voice_keeps_its_side_through_the_gate_and_from_one_way_to_the_other() {
        let route = Arc::new(Route::default());
        let mix = PlayoutMix::default();
        for way in [Way::Relay, Way::Direct] {
            let gate = Gate::new(route.clone(), way, Box::new(Left));
            mix.add_voice(Box::new(Hums), Box::new(gate));
        }
        for want in [Want::Relay, Want::Direct, Want::RelayAtOnce] {
            route.want(want);
            for frame in 0..30 {
                let played = mix.mix(2);
                let ear = |ear: usize| peak(&Vec::from_iter(played.chunks(2).map(|s| s[ear])));
                assert!(ear(0) > 0, "{want:?}, frame {frame}");
                assert_eq!(ear(1), 0, "{want:?}, frame {frame}");
            }
            let way = if want == Want::Direct {
                Way::Direct
            } else {
                Way::Relay
            };
            assert_eq!(route.hears(), way);
        }
    }

    #[test]
    fn hushed_nothing_is_heard_directly_from_the_next_frame() {
        let route = Arc::new(Route::default());
        let ([_, mut direct], _) = gates(&route);
        route.want(Want::Direct);
        plays(&mut direct, 9_000);
        assert_eq!(plays(&mut direct, 9_000), vec![9_000; 960]);
        route.hush(true);
        assert!(plays(&mut direct, 9_000).is_sorted_by(|a, b| a >= b));
        assert_eq!(plays(&mut direct, 9_000), vec![0; 960]);
        // Another stream that arrives meanwhile isn't heard for a frame, either.
        let ([_, mut late], _) = gates(&route);
        assert_eq!(plays(&mut late, 9_000), vec![0; 960]);
        route.hush(false);
        plays(&mut direct, 9_000);
        assert_eq!(plays(&mut direct, 9_000), vec![9_000; 960]);
    }

    #[test]
    fn an_ear_gets_each_frame_once_whichever_way_it_comes() {
        let route = Arc::new(Route::default());
        let heard = Arc::new(Mutex::new(Vec::new()));
        let hear: Hear = {
            let heard = heard.clone();
            Arc::new(move |_: &str, samples: &[i16]| heard.lock().unwrap().push(samples[0]))
        };
        let ears = [Way::Relay, Way::Direct].map(|way| route.ear(way, hear.clone()));
        let both = || {
            (ears[0])("ada", &[1]);
            (ears[1])("ada", &[2]);
        };
        both();
        let ([_, mut direct], _) = gates(&route);
        route.want(Want::Direct);
        plays(&mut direct, 9_000);
        both();
        route.hush(true);
        both();
        assert_eq!(*heard.lock().unwrap(), [1, 2]);
    }

    #[test]
    fn a_relay_that_takes_over_stays_and_says_so_once() {
        let route = Arc::new(Route::default());
        let ([mut relay, mut direct], _) = gates(&route);
        route.want(Want::Direct);
        plays(&mut direct, 100);
        assert_eq!(route.hears(), Way::Direct);
        for _ in 0..15 {
            plays(&mut relay, 9_000);
            plays(&mut direct, 0);
        }
        assert_eq!(route.hears(), Way::Relay);
        assert!(route.took_over());
        assert!(!route.took_over());
        for _ in 0..50 {
            plays(&mut relay, 0);
            plays(&mut direct, 0);
        }
        assert_eq!(route.hears(), Way::Relay, "not back at the next pause");
    }
}
