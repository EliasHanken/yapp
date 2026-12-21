//! Playout started again when a sound card's output changes shape under a call.
//!
//! A Bluetooth headset has two profiles. For music its output is stereo; once anything
//! captures from its microphone, macOS moves it to the call profile, whose output is
//! mono and slower, and back when capture stops. As far as we know the output stays the
//! same device and only its format changes, some time after capture started or stopped:
//! under a call that plays on it, when the call's microphone moves to or from the
//! headset, or when another app opens or closes its microphone.
//!
//! libwebrtc's macOS device module doesn't follow that. Read from the prebuilt's own
//! code (`AudioDeviceMac` in `libwebrtc.a`, webrtc-sdk a6e4448, disassembled; its
//! source isn't in the tree):
//! - `HandleStreamFormatChange`, told of a new stream format on either side, first
//!   compares the new format's channel count with the count it *captures* with. When
//!   they differ it logs "Changing channels not supported" and leaves, before looking
//!   at which side changed: playout stays set up for the format the output had.
//! - `InitRecording` sets that capture count to one for a mono microphone, and nothing
//!   in a call sets it back to two. So with a mono microphone, which a laptop's and a
//!   headset's are, no change that leaves an output in stereo is followed: not the
//!   headset's way back to music, and not a new sample rate alone either. What is heard
//!   from then on is converted for a format the output no longer has.
//! - A change that passes the check is followed (the converter is made again), as the
//!   way into the call profile is for a call that captures in mono.
//! - Only `InitPlayout` reads the output's format afresh, and nothing called it: the
//!   SDK's microphone switch stops and starts capture alone (`switch_recording_device`).
//!
//! So while a call is up, the outputs' shapes (channel count and sample rate) are read
//! every [`POLL`], straight from CoreAudio (`mac`), and when a device's shape changed,
//! playout is stopped and started again ([`Follower`]). No waiting is guessed at: the
//! profile changes some time after the microphone moved, and a restart before that
//! would read the old format and be refused the new one again; a restart once the new
//! format is read can't be early.
//!
//! - Every output is watched, not only the one playout is on: the device module doesn't
//!   say which that is (it follows the system default, and falls back to it, by
//!   itself). The cost is a restart too many, a short gap, when an output the call
//!   doesn't play on changes shape.
//! - Every change of shape restarts playout, also one the device module would have
//!   followed: which count it captures with isn't ours to read.
//! - A restart that fails is told to client-core once ([`CallEvent::DeviceRestarted`])
//!   and tried again at every look until it works: playout is stopped by then, and
//!   nothing else would start it.
//! - After a visit to the call profile, playout stays mono until the app restarts (the
//!   device module only ever lowers its playout channel count). On a stereo output
//!   CoreAudio's converter then plays it on both sides (tried without a device:
//!   `AudioConverter`, mono into stereo, no channel map).
//! - macOS only. Elsewhere nothing is read and no watcher runs: the fault is in the
//!   macOS device module. Windows and Linux weren't looked into; nothing like it is
//!   reported there.
//!
//! Not tried with a real headset: tests never open a microphone or speakers, so that
//! macOS changes the format as described, and that this ends the garbled sound, is
//! still to be seen on one. The logic runs against fakes below; reading the outputs is
//! run by hand (`mac::tests`).

#[cfg(target_os = "macos")]
mod mac;

use std::collections::HashMap;
use std::time::Duration;

use livekit::prelude::PlatformAudio;
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use tokio::task::JoinHandle;
use yapp_client_core::call::{CallError, CallEvent, CallEvents, DeviceKind};

use crate::devices;

/// How often a call reads the outputs' shapes: garbled sound lasts at most this long,
/// plus the restart. A reading took 0.4 ms on the reference Mac (median of 200; 3
/// outputs among 6 devices; the ignored `reading_cost` test in `mac`), on a blocking
/// thread and without libwebrtc: every 500 ms that is under 0.1% of one core. Only
/// while a call is up.
pub(crate) const POLL: Duration = Duration::from_millis(500);

/// One sound card's output, as the system has it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Output {
    /// The system's number for the device. Not forever (see [`crate::devices`]).
    pub device: u32,
    pub shape: Shape,
}

/// What an output takes: the part of its format that playout is set up for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shape {
    pub channels: u32,
    /// Samples a second.
    pub rate: u32,
}

/// The outputs there are, and playout on one of them: CoreAudio and libwebrtc's device
/// module in the app ([`DeviceSpeakers`]), fakes in tests.
pub(crate) trait Speakers: Send + 'static {
    /// Every output now. Only reads; never opens a device.
    fn outputs(&mut self) -> Vec<Output>;
    /// Whether playout is set up. One that isn't reads the format when it starts.
    fn playing(&mut self) -> bool;
    /// Stops playout and starts it again on the device it was on, in that device's
    /// format as it is now. Blocks while the sound card restarts.
    fn restart(&mut self) -> Result<(), CallError>;
}

/// The shape each output was last read with, by its number. One that isn't in
/// a reading is remembered: a headset between two profiles may be gone from a reading
/// or two, and must still be known when it is back in its other shape.
#[derive(Debug, Default)]
struct Shapes(HashMap<u32, Shape>);

impl Shapes {
    /// Takes a reading in, and says whether an output read before has another shape in
    /// it: the change libwebrtc's device module may refuse. Outputs plugged in or out
    /// aren't one (it handles those). A number given to another device meanwhile can
    /// look like one; that costs a restart and nothing else.
    fn changed_by(&mut self, reading: &[Output]) -> bool {
        let mut changed = false;
        for output in reading {
            let before = self.0.insert(output.device, output.shape);
            changed |= before.is_some_and(|before| before != output.shape);
        }
        changed
    }
}

/// Keeps playout in step with the outputs' shapes, one look at a time.
pub(crate) struct Follower<S> {
    speakers: S,
    shapes: Shapes,
    /// Playout must start again: an output changed shape under it, or the last try failed.
    owed: bool,
    /// Why the last restart failed, as client-core was told.
    told: Option<String>,
}

impl<S: Speakers> Follower<S> {
    /// Reads the outputs for the first time. Before the call sets playout up, so that
    /// no change after that is missed.
    pub(crate) fn new(mut speakers: S) -> Self {
        let mut shapes = Shapes::default();
        shapes.changed_by(&speakers.outputs());
        Follower {
            speakers,
            shapes,
            owed: false,
            told: None,
        }
    }

    /// Reads the outputs, and restarts playout if it must. Blocks while it does.
    /// Returns what client-core should hear: a failure once, and that it's over.
    pub(crate) fn look(&mut self) -> Option<CallEvent> {
        let reading = self.speakers.outputs();
        if self.shapes.changed_by(&reading) && self.speakers.playing() {
            tracing::info!(?reading, "an output changed shape; restarting playout");
            self.owed = true;
        }
        if !self.owed {
            return None;
        }
        let restarted = self.speakers.restart().map_err(|e| e.to_string());
        self.owed = restarted.is_err();
        let failed = restarted.as_ref().err();
        if failed == self.told.as_ref() {
            return None;
        }
        self.told = failed.cloned();
        Some(CallEvent::DeviceRestarted(DeviceKind::Output, restarted))
    }
}

/// Looks every [`POLL`] while the call lasts, and reports on `events`.
pub(crate) fn watch<S: Speakers>(mut follower: Follower<S>, events: CallEvents) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tick.tick().await;
            // A restart blocks: not on an async worker.
            let looking = tokio::task::spawn_blocking(move || {
                let event = follower.look();
                (follower, event)
            });
            let Ok((back, event)) = looking.await else {
                return;
            };
            follower = back;
            if let Some(event) = event {
                events.send(event);
            }
        }
    })
}

/// The app's speakers: CoreAudio says what the outputs are, and libwebrtc's device
/// module plays.
pub(crate) struct DeviceSpeakers {
    /// Holds the device module open until a restart under way is done, as a switch does
    /// (`Call::use_device`): a restart that outlives the call must not start playout
    /// on a module nobody holds.
    _open: PlatformAudio,
}

impl DeviceSpeakers {
    /// `None` where the outputs' shapes can't be read (anywhere but macOS): there is
    /// nothing to follow, and no watcher is worth running.
    pub(crate) fn new(platform: PlatformAudio) -> Option<Self> {
        cfg!(target_os = "macos").then_some(DeviceSpeakers { _open: platform })
    }
}

impl Speakers for DeviceSpeakers {
    fn outputs(&mut self) -> Vec<Output> {
        #[cfg(target_os = "macos")]
        {
            mac::outputs()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Vec::new()
        }
    }

    fn playing(&mut self) -> bool {
        LkRuntime::instance().pc_factory().playout_is_initialized()
    }

    /// The SDK's own steps for a switch of speakers (`switch_playout_device`), without
    /// naming a device: the device module keeps the one it was given.
    fn restart(&mut self) -> Result<(), CallError> {
        let _alone = devices::PLAYOUT.lock().unwrap_or_else(|p| p.into_inner());
        let runtime = LkRuntime::instance();
        let factory = runtime.pc_factory();
        let step = |done: bool, what: &str| {
            done.then_some(()).ok_or_else(|| {
                CallError::Devices(format!(
                    "the speakers changed format, and didn't start again ({what} failed)"
                ))
            })
        };
        step(factory.stop_playout(), "stop_playout")?;
        step(factory.init_playout(), "init_playout")?;
        step(factory.start_playout(), "start_playout")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;

    const HEADSET: u32 = 91;
    const BUILT_IN: u32 = 73;

    fn output(device: u32, channels: u32, rate: u32) -> Output {
        let shape = Shape { channels, rate };
        Output { device, shape }
    }

    fn built_in() -> Output {
        output(BUILT_IN, 2, 48_000)
    }

    /// The headset in its music profile (stereo) or its call profile (mono, and
    /// slower), next to the laptop's own speakers.
    fn music() -> Vec<Output> {
        vec![built_in(), output(HEADSET, 2, 44_100)]
    }

    fn call_mode() -> Vec<Output> {
        vec![built_in(), output(HEADSET, 1, 16_000)]
    }

    #[test]
    fn an_output_with_another_channel_count_changed_shape() {
        let mut shapes = Shapes::default();
        assert!(!shapes.changed_by(&call_mode()), "the first reading");
        assert!(!shapes.changed_by(&call_mode()));
        assert!(shapes.changed_by(&music()), "back to music");
        assert!(!shapes.changed_by(&music()), "said once");
        assert!(shapes.changed_by(&call_mode()), "the mirror: into a call");
    }

    #[test]
    fn an_output_at_another_rate_changed_shape_too() {
        // Stereo before and after: refused all the same while capture is mono.
        let mut shapes = Shapes::default();
        shapes.changed_by(&[output(HEADSET, 2, 44_100)]);
        assert!(shapes.changed_by(&[output(HEADSET, 2, 48_000)]));
        assert!(!shapes.changed_by(&[output(HEADSET, 2, 48_000)]));
    }

    #[test]
    fn outputs_plugged_in_or_out_didnt_change_shape() {
        let laptop = vec![built_in()];
        let mut shapes = Shapes::default();
        shapes.changed_by(&laptop);
        assert!(
            !shapes.changed_by(&call_mode()),
            "a mono headset plugged in"
        );
        assert!(!shapes.changed_by(&laptop), "and out");
        assert!(!shapes.changed_by(&[]), "nothing could be read");
        assert!(!shapes.changed_by(&call_mode()), "all back as they were");
        // Plugged in again under a new number, in its other profile.
        let renumbered = vec![built_in(), output(104, 2, 44_100)];
        assert!(!shapes.changed_by(&renumbered));
    }

    #[test]
    fn an_output_gone_from_a_reading_is_known_when_it_is_back_in_another_shape() {
        let mut shapes = Shapes::default();
        shapes.changed_by(&call_mode());
        // Between its profiles the headset has no output to read.
        assert!(!shapes.changed_by(&[built_in()]));
        assert!(shapes.changed_by(&music()));
    }

    /// What a fake did, shared with the test.
    #[derive(Default)]
    struct Did {
        restarts: usize,
    }

    /// Outputs as scripted, one entry a look (the last one stays), and restarts that
    /// fail while `failing` holds any.
    struct Fake {
        looks: VecDeque<Vec<Output>>,
        playing: bool,
        failing: usize,
        did: Arc<Mutex<Did>>,
    }

    impl Fake {
        fn new(looks: &[Vec<Output>]) -> (Fake, Arc<Mutex<Did>>) {
            let did = Arc::new(Mutex::new(Did::default()));
            let fake = Fake {
                looks: looks.iter().cloned().collect(),
                playing: true,
                failing: 0,
                did: did.clone(),
            };
            (fake, did)
        }
    }

    impl Speakers for Fake {
        fn outputs(&mut self) -> Vec<Output> {
            if self.looks.len() > 1 {
                self.looks.pop_front().unwrap()
            } else {
                self.looks.front().cloned().unwrap_or_default()
            }
        }

        fn playing(&mut self) -> bool {
            self.playing
        }

        fn restart(&mut self) -> Result<(), CallError> {
            self.did.lock().unwrap().restarts += 1;
            if self.failing > 0 {
                self.failing -= 1;
                return Err(CallError::Devices("no sound card".into()));
            }
            Ok(())
        }
    }

    fn restarts(did: &Arc<Mutex<Did>>) -> usize {
        did.lock().unwrap().restarts
    }

    #[test]
    fn playout_restarts_once_when_the_headset_goes_back_to_music() {
        // The call's microphone left the headset; its profile follows two looks later.
        let (fake, did) = Fake::new(&[call_mode(), call_mode(), call_mode(), music()]);
        let mut follower = Follower::new(fake);
        assert_eq!(follower.look(), None);
        assert_eq!(follower.look(), None);
        assert_eq!(restarts(&did), 0, "not before the format changed");
        assert_eq!(
            follower.look(),
            None,
            "a restart that works is nothing to tell"
        );
        assert_eq!(restarts(&did), 1);
        assert_eq!(follower.look(), None);
        assert_eq!(restarts(&did), 1, "once");
    }

    #[test]
    fn playout_restarts_when_the_headset_goes_into_a_call_too() {
        let (fake, did) = Fake::new(&[music(), call_mode(), music()]);
        let mut follower = Follower::new(fake);
        follower.look();
        assert_eq!(restarts(&did), 1);
        follower.look();
        assert_eq!(restarts(&did), 2, "and back");
    }

    #[test]
    fn outputs_coming_and_going_restart_nothing() {
        let laptop = vec![built_in()];
        let looks = [
            laptop.clone(),
            music(),
            laptop,
            music(),
            Vec::new(),
            music(),
        ];
        let (fake, did) = Fake::new(&looks);
        let mut follower = Follower::new(fake);
        for _ in 0..7 {
            assert_eq!(follower.look(), None);
        }
        assert_eq!(restarts(&did), 0);
    }

    #[test]
    fn playout_that_isnt_set_up_is_left_alone() {
        let (mut fake, did) = Fake::new(&[call_mode(), music()]);
        fake.playing = false;
        let mut follower = Follower::new(fake);
        assert_eq!(follower.look(), None);
        // Set up later, it read the format then: nothing is owed for the old change.
        follower.speakers.playing = true;
        assert_eq!(follower.look(), None);
        assert_eq!(restarts(&did), 0);
    }

    #[test]
    fn a_restart_that_fails_is_told_once_and_tried_until_it_works() {
        let (mut fake, did) = Fake::new(&[call_mode(), music()]);
        fake.failing = 2;
        let mut follower = Follower::new(fake);
        let failed = follower.look();
        let Some(CallEvent::DeviceRestarted(DeviceKind::Output, Err(why))) = failed else {
            panic!("{failed:?}");
        };
        assert!(why.contains("no sound card"), "{why}");
        // Stopped by the first try: tried again although nothing changes any more.
        follower.speakers.playing = false;
        assert_eq!(follower.look(), None, "the same failure isn't told twice");
        assert_eq!(restarts(&did), 2);
        assert_eq!(
            follower.look(),
            Some(CallEvent::DeviceRestarted(DeviceKind::Output, Ok(()))),
            "it works again"
        );
        assert_eq!(restarts(&did), 3);
        assert_eq!(follower.look(), None);
        assert_eq!(restarts(&did), 3, "and that's the end of it");
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_looks_by_itself_and_reports() {
        let (mut fake, did) = Fake::new(&[call_mode(), music()]);
        fake.failing = 1;
        let (events, mut heard) = CallEvents::channel();
        let watching = watch(Follower::new(fake), events);
        // Within a few looks (the clock is the test's own, and jumps ahead).
        let mut next = async || {
            tokio::time::timeout(4 * POLL, heard.recv())
                .await
                .expect("something to hear")
        };
        let failed = next().await;
        assert!(
            matches!(
                failed,
                Some(CallEvent::DeviceRestarted(DeviceKind::Output, Err(_)))
            ),
            "{failed:?}"
        );
        assert_eq!(
            next().await,
            Some(CallEvent::DeviceRestarted(DeviceKind::Output, Ok(())))
        );
        assert_eq!(restarts(&did), 2);
        watching.abort();
    }
}
