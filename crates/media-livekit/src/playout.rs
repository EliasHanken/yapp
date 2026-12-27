//! Playout started again when a sound card's output changes shape under a call.
//!
//! A Bluetooth headset has two profiles. For music its output is stereo; once anything
//! captures from its microphone, macOS moves it to the call profile, whose output is
//! mono and slower, and back when capture stops. That happens some time after capture
//! started or stopped, under a call that plays on the headset: when the call's
//! microphone moves to or from it, when you mute or unmute on it (libwebrtc stops
//! capture while muted), or when another app opens or closes its microphone. The output
//! stays the same device and only its format changes (seen in CoreAudio's log of a call,
//! 2026-12-23: mono at 16 kHz, then stereo at 44.1 kHz). Should it come back as a device
//! with a new number instead, that is seen here too: outputs are known by their lasting
//! name (CoreAudio's UID), not their number.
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
//!   from then on is converted for a format the output no longer has: mono at 16 kHz,
//!   played as stereo at 44.1 kHz, is several times too fast and too high.
//! - A change that passes the check is followed (the converter is made again), as the
//!   way into the call profile is for a call that captures in mono.
//! - Only `InitPlayout` reads the output's format afresh, and nothing called it: the
//!   SDK's microphone switch stops and starts capture alone (`switch_recording_device`).
//!
//! So while a call is up, the outputs' shapes (channel count and sample rate) are read
//! every [`POLL`], straight from CoreAudio (`core_audio`), and when a device's shape changed,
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
//! - If libwebrtc starts playout by itself between a restart's stop and its setting up
//!   (a first remote track arriving), that read the format afresh too, and the restart
//!   is done (`stop_and_start`).
//! - A restart that fails is told to client-core once ([`CallEvent::DeviceRestarted`],
//!   shown apart from a switch that failed) and tried again until it works: playout is
//!   stopped by then, and nothing else would start it. The tries are at the next look,
//!   then twice as far apart each time, up to [`SLOWEST_RETRY`]; a new change of shape
//!   is tried at once. Other speakers picked meanwhile are only named to the device
//!   module (playout isn't set up, so the SDK's switch starts nothing): the next try
//!   starts playout on them.
//! - If a look panics, following ends for that call, with an error in the log.
//! - After a visit to the call profile, playout stays mono for the rest of the call (the
//!   device module only ever lowers its playout channel count). On a stereo output
//!   CoreAudio's converter then plays it on both sides (tried without a device:
//!   `AudioConverter`, mono into stereo, no channel map). The next call is in stereo
//!   again: the SDK lets the device module go with the last thing that holds it, and the
//!   next one starts afresh (`LkRuntime::instance`; the same log shows it).
//! - macOS only. Elsewhere nothing is read and no watcher runs: the fault is in the
//!   macOS device module. A device that goes away on Windows is [`crate::lost`]'s. Linux
//!   wasn't looked into; nothing like it is reported there.
//!
//! Heard on a real headset in a real call (macOS, 2026-12-23): the microphone moved to it
//! and back, playout restarted at each of the three changes of shape, stereo at 44.1 kHz
//! and mono at 16 kHz, none failed, and voices sounded right after. Not seen on one: that
//! muting on its own microphone changes its profile too (libwebrtc's code says so), and a
//! restart that fails.
//!
//! Tests never open a microphone or speakers. The logic runs against fakes below; that
//! people's volumes stay on their voices is tested on libwebrtc's stand-in for a sound
//! card (tests/playout_hook.rs); reading the outputs is run by hand (`core_audio::tests`).

use std::collections::HashMap;
use std::time::Duration;

use livekit::prelude::PlatformAudio;
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::peer_connection_factory::PeerConnectionFactory;
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use tokio::task::JoinHandle;
use yapp_client_core::call::{CallError, CallEvent, CallEvents, DeviceKind};

use crate::devices;

/// How often a call reads the outputs' shapes: garbled sound lasts at most this long,
/// plus the restart. A reading took about 0.5 ms on the reference Mac (median of 200,
/// three runs: 0.44 to 0.62 ms; 3 outputs among 6 devices; their names are about 0.1 ms
/// of it; the ignored `reading_cost` test in `core_audio`), on a blocking thread and without
/// libwebrtc: every 500 ms that is 0.1% of one core. Only while a call is up.
pub(crate) const POLL: Duration = Duration::from_millis(500);

/// The longest a restart that keeps failing waits before its next try.
const SLOWEST_RETRY: Duration = Duration::from_secs(5);

/// One sound card's output, as the system has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Output {
    /// The system's lasting name for the device (CoreAudio's UID). Unlike its number
    /// (see [`crate::devices`]), the same after it was plugged in again, and whichever
    /// profile a headset is in.
    pub device: String,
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

/// The shape each output was last read with, by its lasting name. One that isn't in a
/// reading is remembered: a headset between two profiles may be gone from a reading or
/// two, or come back as a device with a new number, and must still be known when it is
/// back in its other shape.
#[derive(Debug, Default)]
struct Shapes(HashMap<String, Shape>);

impl Shapes {
    /// Takes a reading in, and says whether an output read before has another shape in
    /// it: the change libwebrtc's device module may refuse. An output never read before
    /// isn't one, nor is one that went away (it handles those). One plugged in again in
    /// another shape is; if playout wasn't on it, that costs a restart and nothing
    /// else.
    fn changed_by(&mut self, reading: &[Output]) -> bool {
        let mut changed = false;
        for output in reading {
            let before = self.0.insert(output.device.clone(), output.shape);
            changed |= before.is_some_and(|before| before != output.shape);
        }
        changed
    }
}

/// When a restart that failed is tried again: at the next look, then after twice as
/// many looks each time, until the tries are [`SLOWEST_RETRY`] apart. Each try stops and
/// sets up the sound card: one that keeps failing shouldn't do so twice a second for
/// the rest of the call.
#[derive(Debug, Default)]
pub(crate) struct Backoff {
    /// Looks from the last try to the next; none (0) until a try failed.
    apart: u32,
    /// Looks still to sit out before the next try.
    left: u32,
}

impl Backoff {
    /// Whether this look is one to try at.
    pub(crate) fn due(&mut self) -> bool {
        let due = self.left == 0;
        self.left = self.left.saturating_sub(1);
        due
    }

    /// A try failed: the next one is twice as far off as this one was.
    pub(crate) fn failed(&mut self) {
        let slowest = (SLOWEST_RETRY.as_millis() / POLL.as_millis()).max(1);
        let slowest = u32::try_from(slowest).unwrap_or(u32::MAX);
        self.apart = self.apart.saturating_mul(2).clamp(1, slowest);
        self.left = self.apart - 1;
    }

    /// Something changed, or it worked: the next try, if any, is at once.
    pub(crate) fn reset(&mut self) {
        *self = Backoff::default();
    }
}

/// Keeps playout in step with the outputs' shapes, one look at a time.
pub(crate) struct Follower<S> {
    speakers: S,
    shapes: Shapes,
    /// Playout must start again: an output changed shape under it, or the last try failed.
    owed: bool,
    /// When to try again after a failure.
    backoff: Backoff,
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
            backoff: Backoff::default(),
            told: None,
        }
    }

    /// Reads the outputs, and restarts playout if it must. Blocks while it does.
    /// Returns what client-core should hear: a failure once, and that it's over.
    pub(crate) fn look(&mut self) -> Option<CallEvent> {
        let reading = self.speakers.outputs();
        // Playout that isn't set up reads the format when it starts, unless it is down
        // because of us. Then a new shape is a new chance: tried at once.
        if self.shapes.changed_by(&reading) && (self.owed || self.speakers.playing()) {
            tracing::info!(?reading, "an output changed shape; restarting playout");
            self.owed = true;
            self.backoff.reset();
        }
        if !self.owed || !self.backoff.due() {
            return None;
        }
        let restarted = self.speakers.restart().map_err(|e| e.to_string());
        self.owed = restarted.is_err();
        match restarted {
            Ok(()) => self.backoff.reset(),
            Err(_) => self.backoff.failed(),
        }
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
    yapp_client_core::spawning::spawn(async move {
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
            let (back, event) = match looking.await {
                Ok(looked) => looked,
                // The look panicked (or the runtime is going): nothing follows the
                // outputs for the rest of this call.
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        "following the outputs' shapes stopped; playout won't be restarted \
                         by itself in this call"
                    );
                    return;
                }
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
            crate::core_audio::outputs()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Vec::new()
        }
    }

    fn playing(&mut self) -> bool {
        LkRuntime::instance().pc_factory().playout_is_initialized()
    }

    fn restart(&mut self) -> Result<(), CallError> {
        let _alone = devices::PLAYOUT.lock().unwrap_or_else(|p| p.into_inner());
        stop_and_start(LkRuntime::instance().pc_factory())
    }
}

/// libwebrtc's own switches for playout: the factory's in the app, a fake's in tests.
/// Each says whether it worked.
trait Switches {
    fn stop(&self) -> bool;
    fn set_up(&self) -> bool;
    fn is_set_up(&self) -> bool;
    fn start(&self) -> bool;
}

impl Switches for PeerConnectionFactory {
    fn stop(&self) -> bool {
        self.stop_playout()
    }

    fn set_up(&self) -> bool {
        self.init_playout()
    }

    fn is_set_up(&self) -> bool {
        self.playout_is_initialized()
    }

    fn start(&self) -> bool {
        self.start_playout()
    }
}

/// A restart: the SDK's own steps for a switch of speakers (`switch_playout_device`),
/// without naming a device, as the device module keeps the one it was given.
fn stop_and_start(playout: &impl Switches) -> Result<(), CallError> {
    let step = |done: bool, what: &str| {
        done.then_some(()).ok_or_else(|| {
            CallError::Devices(format!(
                "the speakers changed format, and didn't start again ({what} failed)"
            ))
        })
    };
    step(playout.stop(), "stop_playout")?;
    // The device module refuses to set up playout that runs. So a no here, with playout
    // set up all the same, means libwebrtc set it up and started it by itself since our
    // stop (a first remote track arrived): that read the format afresh, which is all a
    // restart is for. Starting it is then nothing, and says yes.
    step(playout.set_up() || playout.is_set_up(), "init_playout")?;
    step(playout.start(), "start_playout")
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;

    const HEADSET: &str = "AA-BB-CC-DD-EE-FF:output";
    const BUILT_IN: &str = "BuiltInSpeakerDevice";

    fn output(device: &str, channels: u32, rate: u32) -> Output {
        let shape = Shape { channels, rate };
        Output {
            device: device.to_owned(),
            shape,
        }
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
        let another = vec![built_in(), output("USB Speakers", 2, 44_100)];
        assert!(!shapes.changed_by(&another), "never read before");
    }

    #[test]
    fn an_output_gone_from_a_reading_is_known_when_it_is_back_in_another_shape() {
        let mut shapes = Shapes::default();
        shapes.changed_by(&call_mode());
        // Between its profiles the headset has no output to read, and whichever number
        // the system gives it after, its name is the same.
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

    /// A call as CoreAudio's log had it: the microphone moved to the headset and, twelve
    /// seconds later, back to the laptop's. One device all along, in another shape.
    #[test]
    fn a_headset_into_a_call_and_back_restarts_playout_once_each_way() {
        let of = |channels, rate| vec![built_in(), output(HEADSET, channels, rate)];
        let (stereo, mono) = (of(2, 44_100), of(1, 16_000));
        let looks = [&stereo, &stereo, &mono, &mono, &mono, &stereo, &stereo].map(Clone::clone);
        let (fake, did) = Fake::new(&looks);
        let mut follower = Follower::new(fake);
        let after_each_look: Vec<_> = (1..looks.len())
            .map(|_| {
                assert_eq!(follower.look(), None, "nothing to tell");
                restarts(&did)
            })
            .collect();
        assert_eq!(after_each_look, [0, 1, 1, 1, 2, 2]);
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
        assert_eq!(follower.look(), None, "a look is sat out");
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

    /// The looks, counted from 1, at which `follower` tried a restart.
    fn tries(follower: &mut Follower<Fake>, did: &Arc<Mutex<Did>>, looks: usize) -> Vec<usize> {
        let mut tried = Vec::new();
        for look in 1..=looks {
            let before = restarts(did);
            follower.look();
            if restarts(did) > before {
                tried.push(look);
            }
        }
        tried
    }

    #[test]
    fn a_restart_that_keeps_failing_is_tried_less_and_less_often() {
        let (mut fake, did) = Fake::new(&[call_mode(), music()]);
        fake.failing = usize::MAX;
        let mut follower = Follower::new(fake);
        let tried = tries(&mut follower, &did, 40);
        assert_eq!(
            tried,
            [1, 2, 4, 8, 16, 26, 36],
            "twice as far apart, then level"
        );
        let furthest = tried.windows(2).map(|pair| pair[1] - pair[0]).max();
        assert_eq!(
            furthest.map(|looks| POLL * looks as u32),
            Some(SLOWEST_RETRY),
            "never further apart than that"
        );
    }

    #[test]
    fn after_a_restart_that_worked_the_waits_start_over() {
        // Into a call at the first look, and back to music at the ninth.
        let mut looks = vec![music()];
        looks.extend(std::iter::repeat_n(call_mode(), 8));
        looks.push(music());
        let (mut fake, did) = Fake::new(&looks);
        fake.failing = 3;
        let mut follower = Follower::new(fake);
        assert_eq!(
            tries(&mut follower, &did, 8),
            [1, 2, 4, 8],
            "the last one works"
        );
        follower.speakers.failing = 1;
        assert_eq!(
            tries(&mut follower, &did, 4),
            [1, 2],
            "at the next look again"
        );
    }

    #[test]
    fn a_new_shape_is_a_new_chance_at_once() {
        let mut looks = vec![call_mode()];
        looks.extend(std::iter::repeat_n(music(), 5));
        looks.push(call_mode());
        let (mut fake, did) = Fake::new(&looks);
        fake.failing = usize::MAX;
        let mut follower = Follower::new(fake);
        // Down since the first try, and the next one not due before the eighth look.
        follower.look();
        follower.speakers.playing = false;
        assert_eq!(
            tries(&mut follower, &did, 5),
            [1, 3, 5],
            "the fifth: a new shape"
        );
    }

    /// A sound card's switches: what each answers, and which were thrown, in order.
    struct Card {
        stops: bool,
        sets_up: bool,
        /// Playout turns out set up whatever setting up answered: libwebrtc did it.
        set_up_by_another: bool,
        starts: bool,
        thrown: Mutex<Vec<&'static str>>,
    }

    impl Card {
        fn working() -> Card {
            Card {
                stops: true,
                sets_up: true,
                set_up_by_another: false,
                starts: true,
                thrown: Mutex::new(Vec::new()),
            }
        }

        fn throw(&self, switch: &'static str, answer: bool) -> bool {
            self.thrown.lock().unwrap().push(switch);
            answer
        }

        fn thrown(&self) -> Vec<&'static str> {
            self.thrown.lock().unwrap().clone()
        }
    }

    impl Switches for Card {
        fn stop(&self) -> bool {
            self.throw("stop", self.stops)
        }

        fn set_up(&self) -> bool {
            self.throw("set up", self.sets_up)
        }

        fn is_set_up(&self) -> bool {
            self.sets_up || self.set_up_by_another
        }

        fn start(&self) -> bool {
            self.throw("start", self.starts)
        }
    }

    /// Which step `card`'s restart says failed.
    fn failed_at(card: &Card) -> String {
        match stop_and_start(card) {
            Err(CallError::Devices(why)) => why,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_restart_stops_sets_up_and_starts() {
        let card = Card::working();
        assert!(stop_and_start(&card).is_ok());
        assert_eq!(card.thrown(), ["stop", "set up", "start"]);
    }

    #[test]
    fn playout_that_libwebrtc_set_up_meanwhile_counts_as_restarted() {
        // A first remote track arrived between our stop and our setting up: libwebrtc
        // set playout up and started it, which read the format afresh. Setting up says
        // no to playout that runs; starting it is then nothing, and says yes.
        let card = Card {
            sets_up: false,
            set_up_by_another: true,
            ..Card::working()
        };
        assert!(stop_and_start(&card).is_ok());
        assert_eq!(card.thrown(), ["stop", "set up", "start"]);
    }

    #[test]
    fn a_restart_says_which_step_failed_and_goes_no_further() {
        let card = Card {
            stops: false,
            ..Card::working()
        };
        assert!(failed_at(&card).contains("stop_playout"));
        assert_eq!(card.thrown(), ["stop"], "still playing: left as it is");

        let card = Card {
            sets_up: false,
            ..Card::working()
        };
        assert!(failed_at(&card).contains("init_playout"));
        assert_eq!(card.thrown(), ["stop", "set up"]);

        // Set up by libwebrtc or by us, one that won't start is a failure.
        for set_up_by_another in [false, true] {
            let card = Card {
                sets_up: !set_up_by_another,
                set_up_by_another,
                starts: false,
                ..Card::working()
            };
            assert!(failed_at(&card).contains("start_playout"));
        }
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

    /// Speakers that take until told to restart, and say when they're let go.
    struct Slow {
        fake: Fake,
        restarting: std::sync::mpsc::Sender<()>,
        go_on: std::sync::mpsc::Receiver<()>,
        _held: Arc<()>,
    }

    impl Speakers for Slow {
        fn outputs(&mut self) -> Vec<Output> {
            self.fake.outputs()
        }

        fn playing(&mut self) -> bool {
            self.fake.playing()
        }

        fn restart(&mut self) -> Result<(), CallError> {
            self.restarting.send(()).unwrap();
            self.go_on.recv().unwrap();
            self.fake.restart()
        }
    }

    /// The device module is held until then, so a restart never runs on one that's gone.
    #[tokio::test]
    async fn a_call_left_during_a_restart_lets_the_speakers_go_once_its_done() {
        let (fake, did) = Fake::new(&[call_mode(), music(), call_mode()]);
        let (restarting, begun) = std::sync::mpsc::channel();
        let (go_on, told) = std::sync::mpsc::channel();
        let held = Arc::new(());
        let speakers = Slow {
            fake,
            restarting,
            go_on: told,
            _held: held.clone(),
        };
        let (events, mut heard) = CallEvents::channel();
        let watching = watch(Follower::new(speakers), events);
        let begun = tokio::task::spawn_blocking(move || begun.recv_timeout(10 * POLL));
        begun.await.unwrap().expect("a restart begins");

        watching.abort();
        assert!(watching.await.unwrap_err().is_cancelled(), "at once");
        assert_eq!(Arc::strong_count(&held), 2, "held while it restarts");
        go_on.send(()).unwrap();
        let let_go = async {
            while Arc::strong_count(&held) > 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(10 * POLL, let_go)
            .await
            .expect("let go");
        assert_eq!(restarts(&did), 1, "and no other");
        assert_eq!(heard.recv().await, None);
    }

    /// Counts the errors logged on this thread while it is the thread's subscriber.
    struct Errors(Arc<Mutex<usize>>);

    impl tracing::Subscriber for Errors {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() == tracing::Level::ERROR {
                *self.0.lock().unwrap() += 1;
            }
        }

        fn enter(&self, _: &tracing::span::Id) {}

        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// Speakers whose reading breaks after the first.
    struct Broken {
        read: bool,
    }

    impl Speakers for Broken {
        fn outputs(&mut self) -> Vec<Output> {
            assert!(
                !std::mem::replace(&mut self.read, true),
                "the reading broke"
            );
            music()
        }

        fn playing(&mut self) -> bool {
            true
        }

        fn restart(&mut self) -> Result<(), CallError> {
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn following_that_stops_by_itself_says_so_in_the_log() {
        let errors = Arc::new(Mutex::new(0));
        let _logged = tracing::subscriber::set_default(Errors(errors.clone()));
        let (events, _heard) = CallEvents::channel();
        let watching = watch(Follower::new(Broken { read: false }), events);
        // The look panics on its blocking thread; the watcher ends, and not silently.
        tokio::time::timeout(4 * POLL, watching)
            .await
            .expect("the watcher ends")
            .expect("by itself");
        assert_eq!(*errors.lock().unwrap(), 1);
    }
}
