//! A call's noise suppression: the preset chosen, carried out while the call runs.
//!
//! Choosing a preset sets libwebrtc's part of the chain (its suppressor, on the
//! microphone track) and ours (the processor), without republishing anything. A watch
//! every [`EVERY`] follows what the processor does: when it gave up, libwebrtc's
//! suppressor takes over, and the call hears what runs, and why it's a fallback, whenever
//! that changes. The log says so too, at info (no names, no devices), as it does each
//! time the processor tries Strong again after a cool-down. Such a try is told only once
//! it has held for [`HOLD`], so one that fails at once doesn't flash "Strong" in the app.
//! Should the line you set fail, silence goes out, and the call hears that nobody hears you.
//! It passes on how loud you turned out to be at this microphone, for the next call.
//! The watch also sums up DFN3's late frames in the log while they happen.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use yapp_client_core::call::{
    CallEvent, CallEvents, MicrophoneState, NoiseFallback, NoiseSuppression, VoiceLevel,
};

use super::frames::{FrameCounts, LateLog};
use super::{Chain, NoiseControl, active, chain, chain_running};

/// How often what the processor does is looked at.
const EVERY: Duration = Duration::from_millis(100);
/// How long Strong must run after the processor tried it again before the call hears
/// it runs as chosen: a second, past the 100 frames a fallback is judged on.
const HOLD: Duration = Duration::from_secs(1);

/// The call hears of your level when it moved by this much, in dB: it wanders by less.
const MOVED: u8 = 2;

/// Sets libwebrtc's part of a chain.
pub(crate) type SetChain = Box<dyn Fn(Chain) + Send + Sync>;

/// Cheap to clone; all clones steer the same call.
#[derive(Clone)]
pub(crate) struct CallNoise(Arc<Inner>);

struct Inner {
    control: NoiseControl,
    set_chain: SetChain,
    events: CallEvents,
    state: Mutex<State>,
}

struct State {
    preset: NoiseSuppression,
    /// libwebrtc's part as last set.
    chain: Option<Chain>,
    /// What the call was last told runs, and why it's a fallback.
    told: Option<(NoiseSuppression, Option<NoiseFallback>)>,
    /// The processor's tries at Strong again, as last logged.
    retries: u32,
    /// Since when it has run as chosen again after a fallback, not yet told ([`HOLD`]).
    recovering_since: Option<Instant>,
    /// A preset was chosen since the call was last told: what follows is news at once.
    chosen_anew: bool,
    /// How loud you are at this microphone, as the call knows it.
    level: Option<VoiceLevel>,
    /// The call was told that nothing goes out, as the line you set failed.
    silenced: bool,
    /// And that the line set now keeps you silent.
    told_too_high: bool,
    late_log: LateLog,
}

impl CallNoise {
    /// Steers the processor behind `control` and libwebrtc's part through `set_chain`,
    /// starting with `preset`.
    pub(crate) fn new(
        control: NoiseControl,
        set_chain: SetChain,
        preset: NoiseSuppression,
        events: CallEvents,
    ) -> CallNoise {
        let noise = CallNoise(Arc::new(Inner {
            control,
            set_chain,
            events,
            state: Mutex::new(State {
                preset,
                chain: None,
                told: None,
                retries: 0,
                recovering_since: None,
                chosen_anew: true,
                level: None,
                silenced: false,
                told_too_high: false,
                late_log: LateLog::default(),
            }),
        }));
        noise.apply(preset);
        noise
    }

    /// Switches to `preset`, live. Choosing Strong again after it fell back gives DFN3
    /// another chance.
    pub(crate) fn apply(&self, preset: NoiseSuppression) {
        let ml = chain(preset).ml;
        if ml {
            self.0.control.load_dfn3();
        }
        self.0.control.want(ml);
        {
            let mut state = self.lock();
            state.preset = preset;
            state.chosen_anew = true;
        }
        self.check();
    }

    /// Send silence under this, in dBFS, or decide by itself.
    pub(crate) fn silent_below(&self, db: Option<i8>) {
        if self.0.control.silent_below(db) {
            self.lock().told_too_high = false;
        }
    }

    /// Gives the line you set another chance if it failed. The call hears that you're heard
    /// again; if it fails once more, it hears that next.
    pub(crate) fn try_the_line_again(&self) {
        let mut state = self.lock();
        self.0.control.try_the_line_again();
        self.say_silenced(&mut state, false);
    }

    /// Tells the call whether nothing goes out because the line failed, if that's news.
    fn say_silenced(&self, state: &mut State, silenced: bool) {
        if std::mem::replace(&mut state.silenced, silenced) != silenced {
            let microphone = match silenced {
                true => MicrophoneState::Lost,
                false => MicrophoneState::InTheCall,
            };
            self.0.events.send(CallEvent::Microphone(microphone));
        }
    }

    /// Another microphone from now on, at which you're usually this loud, if known.
    pub(crate) fn new_microphone(&self, level: Option<VoiceLevel>) {
        let mut state = self.lock();
        self.0.control.new_microphone(level);
        state.level = level;
    }

    /// What became of the frames handed to DFN3 in this call so far.
    pub(crate) fn frames(&self) -> FrameCounts {
        self.0.control.frames()
    }

    /// Follows what the processor does, every [`EVERY`], until aborted.
    pub(crate) fn watch(&self) -> JoinHandle<()> {
        let noise = self.clone();
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval(EVERY);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                ticks.tick().await;
                noise.check();
                let frames = noise.frames();
                noise.lock().late_log.log(Instant::now(), frames);
            }
        })
    }

    /// Brings libwebrtc's part in line with what the processor does, and tells the call
    /// what runs (and why, if it's a fallback) if that changed.
    pub(crate) fn check(&self) {
        let (running, why) = self.0.control.running_and_why();
        let retries = self.0.control.retries();
        let mut state = self.lock();
        if let Some(level) = self.0.control.learned()
            && (state.level).is_none_or(|known| known.db().abs_diff(level.db()) >= MOVED)
        {
            state.level = Some(level);
            self.0.events.send(CallEvent::VoiceLevel(Some(level)));
        }
        if self.0.control.has_forgotten() && state.level.take().is_some() {
            self.0.events.send(CallEvent::VoiceLevel(None));
        }
        if self.0.control.keeps_you_silent() && !state.told_too_high {
            state.told_too_high = true;
            self.0.events.send(CallEvent::LineKeepsYouSilent);
        }
        self.say_silenced(&mut state, self.0.control.is_silenced());
        let wanted = chain_running(state.preset, running);
        if state.chain != Some(wanted) {
            (self.0.set_chain)(wanted);
            state.chain = Some(wanted);
        }
        if retries != state.retries {
            tracing::info!(
                retries,
                "noise suppression: trying Strong again after a cool-down"
            );
            state.retries = retries;
        }
        let now = active(state.preset, running);
        // The processor always says why it falls back; never leave the app without one.
        let fallback = (now != state.preset).then(|| why.unwrap_or(NoiseFallback::Unavailable));
        if state.told == Some((now, fallback)) {
            state.recovering_since = None;
            return;
        }
        let fell_back = state.told.is_some_and(|(_, why)| why.is_some());
        if fell_back && fallback.is_none() && !state.chosen_anew {
            // The processor's own try: told once it has held.
            let at = self.0.control.now();
            let since = *state.recovering_since.get_or_insert(at);
            if at.duration_since(since) < HOLD {
                return;
            }
        }
        state.recovering_since = None;
        state.chosen_anew = false;
        match fallback {
            Some(why) => tracing::info!(
                chosen = ?state.preset,
                running = ?now,
                ?why,
                "noise suppression fell back"
            ),
            None if fell_back => {
                tracing::info!(running = ?now, "noise suppression runs as chosen again");
            }
            None => {}
        }
        self.0.events.send(CallEvent::NoiseSuppression {
            running: now,
            fallback,
        });
        state.told = Some((now, fallback));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use livekit::webrtc::native::capture_processing::CaptureProcessor as _;
    use tokio::sync::mpsc::UnboundedReceiver;

    use super::super::{CaptureNoise, FRAME};
    use super::*;

    struct Fixture {
        noise: CallNoise,
        processor: CaptureNoise,
        chains: Arc<Mutex<Vec<Chain>>>,
        events: UnboundedReceiver<CallEvent>,
    }

    fn start(preset: NoiseSuppression) -> Fixture {
        let (processor, control) = CaptureNoise::new(None);
        let chains = Arc::new(Mutex::new(Vec::new()));
        let (events, rx) = CallEvents::channel();
        let set: SetChain = Box::new({
            let chains = chains.clone();
            move |c| chains.lock().unwrap().push(c)
        });
        Fixture {
            noise: CallNoise::new(control, set, preset, events),
            processor,
            chains,
            events: rx,
        }
    }

    fn told(events: &mut UnboundedReceiver<CallEvent>) -> Vec<NoiseSuppression> {
        told_why(events).into_iter().map(|(n, _)| n).collect()
    }

    fn told_why(
        events: &mut UnboundedReceiver<CallEvent>,
    ) -> Vec<(NoiseSuppression, Option<NoiseFallback>)> {
        let mut told = vec![];
        while let Ok(event) = events.try_recv() {
            if let CallEvent::NoiseSuppression { running, fallback } = event {
                told.push((running, fallback));
            }
        }
        told
    }

    #[test]
    fn each_preset_sets_its_chain_and_says_so_once() {
        let mut f = start(NoiseSuppression::Off);
        assert_eq!(*f.chains.lock().unwrap(), [chain(NoiseSuppression::Off)]);
        assert_eq!(told(&mut f.events), [NoiseSuppression::Off]);

        f.noise.apply(NoiseSuppression::Standard);
        f.noise.apply(NoiseSuppression::Standard);
        f.noise.check();
        assert_eq!(
            *f.chains.lock().unwrap(),
            [
                chain(NoiseSuppression::Off),
                chain(NoiseSuppression::Standard)
            ]
        );
        assert_eq!(told(&mut f.events), [NoiseSuppression::Standard]);
    }

    #[test]
    fn a_line_too_high_for_you_is_said_once_until_its_moved() {
        use super::super::IN_A_CALL;
        use super::super::gain_tests::sentence;

        let (mut processor, control) = CaptureNoise::new(Some(IN_A_CALL));
        let (events, mut rx) = CallEvents::channel();
        let noise = CallNoise::new(control, Box::new(|_| {}), NoiseSuppression::Off, events);
        let mut talk = |line, times: usize| {
            noise.silent_below(Some(line));
            for _ in 0..times {
                let mut said = sentence(-30.0);
                (said.chunks_mut(FRAME)).for_each(|f| processor.process_frame(f));
                noise.check();
            }
            std::iter::from_fn(|| rx.try_recv().ok())
                .filter(|event| *event == CallEvent::LineKeepsYouSilent)
                .count()
        };
        assert_eq!(talk(-50, 12), 0, "it lets you by");
        assert_eq!(talk(-5, 1), 0, "not for a word");
        assert_eq!(talk(-5, 12), 1);
        assert_eq!(talk(-5, 12), 0, "said");
        assert_eq!(talk(-6, 12), 1, "moved, and still too high");
    }

    /// So it can be seen in the app without a microphone, whatever cleans up the sound.
    #[test]
    fn the_made_up_speech_is_kept_silent_by_a_line_too_high_and_then_said() {
        use super::super::{IN_A_CALL, clock};
        use NoiseSuppression::{Off, Standard, Strong};
        for preset in [Off, Standard, Strong] {
            let (mut processor, control) =
                CaptureNoise::with_clock(Some(IN_A_CALL), clock::untimed());
            let (events, mut rx) = CallEvents::channel();
            let noise = CallNoise::new(control, Box::new(|_| {}), preset, events);
            noise.silent_below(Some(0));
            let speech = crate::Headless::speech();
            let said = (0..1_500).any(|n| {
                let mut frame = [0; FRAME];
                speech(n, &mut frame);
                let mut frame = frame.map(f32::from);
                processor.process_frame(&mut frame);
                noise.check();
                std::iter::from_fn(|| rx.try_recv().ok())
                    .any(|event| event == CallEvent::LineKeepsYouSilent)
            });
            assert!(said, "{preset:?}: not within 15 s");
        }
    }

    #[test]
    fn a_line_that_fails_tells_the_call_nobody_hears_you() {
        use super::super::line::Line;

        let mut f = start(NoiseSuppression::Off);
        f.processor = f.processor.with_line(Line::that_panics());
        f.noise.silent_below(Some(-40));
        let mut said = |noise: &CallNoise| {
            noise.check();
            std::iter::from_fn(|| f.events.try_recv().ok())
                .filter_map(|event| match event {
                    CallEvent::Microphone(state) => Some(state),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(said(&f.noise), []);
        f.processor.process_frame(&mut [9_000.0; FRAME]);
        assert_eq!(said(&f.noise), [MicrophoneState::Lost]);
        assert_eq!(said(&f.noise), [], "once");
        f.noise.try_the_line_again();
        f.processor.process_frame(&mut [9_000.0; FRAME]);
        assert_eq!(said(&f.noise), [MicrophoneState::InTheCall]);
    }

    #[test]
    fn strong_too_slow_tells_the_call_why_and_strong_again_once_it_keeps_up() {
        use std::time::Duration;

        use super::super::clock::TestClock;
        use super::super::offload::Offloaded;
        use super::super::processor::COOL_DOWN;
        use super::super::tests::{stuck, until_dfn3_has_room};

        // DFN3 stuck, on a clock whose every look moves it on, so each wait ends.
        let clock = TestClock::stepping(Duration::from_micros(50));
        let (mut processor, control) = CaptureNoise::with_clock(None, clock.clone());
        let (model, release) = stuck();
        control.offer_dfn3(Offloaded::start(clock.clone(), move || Ok(Box::new(model))));
        let (events, mut rx) = CallEvents::channel();
        let noise = CallNoise::new(control, Box::new(|_| {}), NoiseSuppression::Strong, events);
        macro_rules! frames {
            ($n:expr) => {
                for _ in 0..$n {
                    clock.advance(Duration::from_millis(10));
                    processor.process_frame(&mut [0.0; FRAME]);
                }
                noise.check();
            };
        }
        frames!(12);
        assert_eq!(
            told_why(&mut rx),
            [
                (NoiseSuppression::Strong, None),
                (NoiseSuppression::Standard, Some(NoiseFallback::TooSlow))
            ],
            "Strong, then the fallback and why"
        );

        // After the cool-down Strong is tried, still too slow: it fails within a few
        // frames, and the call never hears of the try.
        clock.advance(COOL_DOWN);
        frames!(3);
        frames!(12);
        assert_eq!(told_why(&mut rx), [], "no flash of Strong");

        // The machine has time again; after the next cool-down Strong is tried and
        // stays: told once it has run for a second.
        release.open(true);
        clock.set_step(Duration::ZERO);
        until_dfn3_has_room(&processor);
        clock.advance(2 * COOL_DOWN);
        frames!(10);
        assert_eq!(told_why(&mut rx), [], "not yet");
        frames!(100);
        assert_eq!(told_why(&mut rx), [(NoiseSuppression::Strong, None)]);
        drop(release);
    }

    #[test]
    fn strong_given_up_hands_over_to_libwebrtcs_suppressor_until_chosen_again() {
        let mut f = start(NoiseSuppression::Strong);
        assert_eq!(
            f.chains.lock().unwrap().last(),
            Some(&chain(NoiseSuppression::Strong))
        );
        assert_eq!(told(&mut f.events), [NoiseSuppression::Strong]);

        // A capture format it can't take: it gives up at the first frame.
        f.processor.initialize(47_900, 1);
        f.processor.process_frame(&mut [0.0; 479]);
        f.noise.check();
        assert_eq!(
            f.chains.lock().unwrap().last(),
            Some(&chain(NoiseSuppression::Standard)),
            "libwebrtc's suppressor takes over"
        );
        assert_eq!(told(&mut f.events), [NoiseSuppression::Standard]);

        // Chosen again: Strong's chain while it tries again.
        f.noise.apply(NoiseSuppression::Off);
        f.noise.apply(NoiseSuppression::Strong);
        f.processor.initialize(48_000, 1);
        f.processor.process_frame(&mut [0.0; FRAME]);
        f.noise.check();
        assert_eq!(
            f.chains.lock().unwrap().last(),
            Some(&chain(NoiseSuppression::Strong))
        );
        assert_eq!(told(&mut f.events).last(), Some(&NoiseSuppression::Strong));
    }
}
