//! A call's noise suppression: the preset chosen, carried out while the call runs.
//!
//! Choosing a preset sets libwebrtc's part of the chain (its suppressor and gain
//! control, on the microphone track) and ours (the processor), without republishing
//! anything. A watch every [`EVERY`] follows what the processor does: when it gave up,
//! libwebrtc's suppressor takes over, and the call hears what runs whenever that
//! changes. The watch also sums up DFN3's late frames in the log while they happen.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use yapp_client_core::call::{CallEvent, CallEvents, NoiseSuppression};

use super::frames::{FrameCounts, LateLog};
use super::{Chain, NoiseControl, active, chain, chain_running};

/// How often what the processor does is looked at.
const EVERY: Duration = Duration::from_millis(100);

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
    /// What the call was last told runs.
    told: Option<NoiseSuppression>,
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
        self.lock().preset = preset;
        self.check();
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
    /// what runs if that changed.
    pub(crate) fn check(&self) {
        let running = self.0.control.running();
        let mut state = self.lock();
        let wanted = chain_running(state.preset, running);
        if state.chain != Some(wanted) {
            (self.0.set_chain)(wanted);
            state.chain = Some(wanted);
        }
        let now = active(state.preset, running);
        if state.told != Some(now) {
            self.0.events.send(CallEvent::NoiseSuppression(now));
            state.told = Some(now);
        }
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
        let (processor, control) = CaptureNoise::new(false);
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
        let mut told = vec![];
        while let Ok(event) = events.try_recv() {
            if let CallEvent::NoiseSuppression(n) = event {
                told.push(n);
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
