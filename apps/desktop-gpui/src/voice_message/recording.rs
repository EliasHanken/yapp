//! Recording a voice message, on a thread of its own. The microphone opens as a
//! [`Recording`] starts, and closes when it's stopped, dropped, five minutes long or gives
//! nothing at all.
//!
//! While it goes on, a call neither hears you nor plays. So it always ends, whatever
//! happens to that thread or to the microphone: a panic is caught, and what doesn't come
//! back is given up ([`Recording::look`]).
//!
//! The sound stays in this process's memory.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use yapp_media_livekit::clips::{Recorded, Recorder, recorder};

use super::devices::Devices;
use super::patience::Patience;
use crate::mic_test::streams::Stream;

/// How often what was heard is encoded: far less than the second its queue holds.
const TICK: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 50 });
/// A microphone that gives nothing for this long, not even silence, is stuck. Longer than
/// a Bluetooth one takes to begin.
#[cfg(not(test))]
const STUCK_AFTER: Duration = Duration::from_secs(5);

/// Given up if by then the thread hasn't done so itself: it hangs, most likely in opening
/// the microphone. Counted anew once that has opened. Once something was recorded, it's
/// only ended, and gets [`FINISHES_WITHIN`] to keep that.
/// More in tests, where a slow machine may take its time to load the noise suppression.
const HANGS_AFTER: Duration = Duration::from_secs(if cfg!(test) { 10 } else { 6 });
/// How long you wait after Stop when nothing was recorded yet.
const STOPS_WITHIN: Duration = Duration::from_secs(1);
/// And when something was, which would be lost: more than finishing it ever takes.
const FINISHES_WITHIN: Duration = Duration::from_secs(10);
/// A microphone that takes longer to close isn't waited for. More in tests, where a slow
/// machine may be late to run the thread that closes it, but less than [`FINISHES_WITHIN`].
const CLOSES_WITHIN: Duration = Duration::from_secs(if cfg!(test) { 6 } else { 2 });

/// What became of a recording.
#[derive(Debug)]
pub(super) struct Outcome {
    /// What was recorded; `None` if nothing was.
    pub(super) recorded: Option<Recorded>,
    /// Whether the microphone gave anything but silence. One the system won't let us
    /// have gives silence, not an error.
    pub(super) heard: bool,
    pub(super) end: End,
    /// Whether the microphone is closed: if not, it may still be shown as in use.
    pub(super) closed: bool,
}

/// Why a recording ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum End {
    /// You stopped it.
    Stopped,
    /// It's as long as a voice message may be.
    Full,
    /// The microphone couldn't be opened, or stopped: why.
    Failed(String),
}

/// What the thread, the microphone's callback and the app share.
#[derive(Default)]
struct Shared {
    /// The loudest since the bar last looked, as `f32` bits (never negative, so their
    /// order is the numbers').
    loudest: AtomicU32,
    heard: AtomicBool,
    millis: AtomicU64,
    /// The microphone has opened.
    opened: AtomicBool,
    /// Nothing more is recorded, even if the microphone is open still or opens only now.
    over: AtomicBool,
    outcome: Mutex<Option<Outcome>>,
}

/// A recording under way. Dropping it closes the microphone and forgets the sound.
pub(super) struct Recording {
    shared: Arc<Shared>,
    stop: Sender<()>,
    stopping: bool,
    patience: Patience,
    /// There until its microphone is closed, or didn't open.
    microphone: Weak<()>,
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.shared.over.store(true, Ordering::Relaxed);
    }
}

impl Recording {
    /// Record with `devices`, whose microphone opens after `wait`.
    pub(super) fn start(devices: Devices, wait: Duration) -> Recording {
        let shared = Arc::new(Shared::default());
        let (stop, stopped) = mpsc::channel();
        let in_use = Arc::new(());
        let microphone = Arc::downgrade(&in_use);
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-voice-message".into())
                .spawn(move || {
                    let outcome = caught(|| run(&devices, wait, &shared, &stopped, in_use));
                    if let Some(outcome) = outcome.unwrap_or_else(|why| Some(failed(why))) {
                        shared.end(outcome);
                    }
                })
        };
        if let Err(e) = thread {
            shared.end(failed(e.to_string()));
        }
        Recording {
            shared,
            stop,
            stopping: false,
            patience: Patience::new(Instant::now()),
            microphone,
        }
    }

    /// Says for how long its microphone is in use, also after this is gone: it can be
    /// upgraded until then.
    pub(super) fn microphone(&self) -> Weak<()> {
        self.microphone.clone()
    }

    /// Stop: [`Self::take_outcome`] has the recording a moment later.
    pub(super) fn stop(&mut self) {
        let _ = self.stop.send(());
        if !self.stopping {
            self.stopping = true;
            self.patience.restart();
        }
    }

    /// Look at it now and then while it goes on: it ends if its thread hangs.
    pub(super) fn look(&mut self, now: Instant) {
        let millis = self.shared.millis.load(Ordering::Relaxed);
        let finishing = self.stopping || self.shared.over.load(Ordering::Relaxed);
        let limit = match millis {
            0 if self.stopping => STOPS_WITHIN,
            1.. if finishing => FINISHES_WITHIN,
            _ => HANGS_AFTER,
        };
        let opened = u64::from(self.shared.opened.load(Ordering::Relaxed));
        if self.patience.is_over(millis + opened, limit, now) {
            if millis > 0 && !finishing {
                log::warn!("recording a voice message stands still, {millis} ms in: ended");
                self.shared.over.store(true, Ordering::Relaxed);
                self.patience.restart();
                return;
            }
            let why = match millis {
                0 => "the microphone didn't start",
                _ => WENT_WRONG,
            };
            // Ended by itself just now: that stands.
            let mut outcome = self.shared.lock();
            outcome.get_or_insert_with(|| {
                log::warn!("recording a voice message hangs, {millis} ms in: given up");
                Outcome {
                    closed: millis == 0,
                    ..failed(why.into())
                }
            });
        }
    }

    /// How it ended, once it has.
    pub(super) fn take_outcome(&self) -> Option<Outcome> {
        self.shared.lock().take()
    }

    pub(super) fn length(&self) -> Duration {
        Duration::from_millis(self.shared.millis.load(Ordering::Relaxed))
    }

    /// The loudest since this was last asked, from 0 to 1.
    pub(super) fn take_level(&self) -> f32 {
        f32::from_bits(self.shared.loudest.swap(0, Ordering::Relaxed))
    }

    pub(super) fn heard_anything(&self) -> bool {
        self.shared.heard.load(Ordering::Relaxed)
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Outcome>> {
        // Nothing here holds an invariant a panic midway could break.
        self.outcome.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, outcome: Outcome) {
        *self.lock() = Some(outcome);
    }
}

fn failed(why: String) -> Outcome {
    Outcome {
        recorded: None,
        heard: false,
        end: End::Failed(why),
        closed: true,
    }
}

const WENT_WRONG: &str = "something went wrong";

/// What `f` gives, or that it panicked.
fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    // What a panic may leave half done is dropped, or finished under this again.
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| WENT_WRONG.to_owned())
}

/// Close `microphone`, which is `in_use` until then; false if that takes too long.
/// Elsewhere, as it may never be done.
fn close(microphone: Stream, in_use: Arc<()>) -> bool {
    let (closed, is_closed) = mpsc::channel();
    // Without a thread for it, it's closed right here.
    let closing = std::thread::Builder::new()
        .name("yapp-voice-closing".into())
        .spawn(move || {
            drop(microphone);
            drop(in_use);
            let _ = closed.send(());
        });
    let closed = closing.is_err() || is_closed.recv_timeout(CLOSES_WITHIN).is_ok();
    if !closed {
        log::warn!("a voice message's microphone doesn't close: not waited for");
    }
    closed
}

/// How long the microphone of `devices` may give nothing. In tests, one that's stuck on
/// purpose is given up soon, and any other never: a slow machine may stop for that long.
fn stuck_after(#[cfg_attr(not(test), expect(unused))] devices: &Devices) -> Duration {
    #[cfg(test)]
    return match devices.picked.pretend {
        Some(super::pretend::Pretend::Stuck) => Duration::from_secs(2),
        _ => Duration::MAX,
    };
    #[cfg(not(test))]
    STUCK_AFTER
}

/// The thread: record until something ends it. `None` once nobody wants it any more.
fn run(
    devices: &Devices,
    wait: Duration,
    shared: &Arc<Shared>,
    stopped: &Receiver<()>,
    in_use: Arc<()>,
) -> Option<Outcome> {
    match stopped.recv_timeout(wait) {
        Ok(()) => {
            return Some(Outcome {
                recorded: None,
                heard: false,
                end: End::Stopped,
                closed: true,
            });
        }
        Err(RecvTimeoutError::Disconnected) => return None,
        Err(RecvTimeoutError::Timeout) => {}
    }
    let mut made = None;
    let opened = devices.open_microphone(|setup, rate| {
        #[cfg_attr(not(test), expect(unused_mut))]
        let (mut recorder, mut feed) = recorder(setup, rate)?;
        #[cfg(test)]
        if devices.picked.pretend == Some(super::pretend::Pretend::NearlyFull) {
            let nearly = yapp_protocol::voice_messages::LONGEST - Duration::from_secs(1);
            recorder.pretend_recorded(nearly)?;
        }
        #[cfg(test)]
        if devices.picked.pretend == Some(super::pretend::Pretend::SlowToEncode) {
            recorder.pretend_slow(Duration::from_millis(30));
        }
        #[cfg(test)]
        if devices.picked.pretend == Some(super::pretend::Pretend::LineFails) {
            recorder.pretend_line_fails();
        }
        made = Some(recorder);
        let shared = shared.clone();
        Ok(move |sound: &[f32], channels: usize| {
            if shared.over.load(Ordering::Relaxed) {
                return;
            }
            let loudest = feed.hear(sound, channels);
            shared
                .loudest
                .fetch_max(loudest.to_bits(), Ordering::Relaxed);
            if sound.iter().any(|s| *s != 0.0) {
                shared.heard.store(true, Ordering::Relaxed);
            }
        })
    });
    let (microphone, mut recorder) = match (opened, made) {
        (Ok(microphone), Some(recorder)) => (microphone, recorder),
        (Err(why), _) => return Some(failed(why)),
        (Ok(_), None) => return Some(failed("nothing listens to it".into())),
    };
    shared.opened.store(true, Ordering::Relaxed);
    let stuck_after = stuck_after(devices);
    let went_on = caught(|| go_on(&microphone, &mut recorder, stuck_after, shared, stopped));
    let end = went_on.unwrap_or_else(|why| Some(End::Failed(why)));
    // Closed before the recording is finished: nothing more is heard than was asked for.
    shared.over.store(true, Ordering::Relaxed);
    let closed = close(microphone, in_use);
    let end = end?;
    Some(match caught(|| recorder.finish()).flatten() {
        Ok(recorded) => Outcome {
            recorded,
            heard: shared.heard.load(Ordering::Relaxed),
            end,
            closed,
        },
        Err(why) => Outcome {
            closed,
            ..failed(why)
        },
    })
}

/// Record until something ends it, also no sound for `stuck_after`, and say what. `None`
/// once nobody wants it any more.
fn go_on(
    microphone: &Stream,
    recorder: &mut Recorder,
    stuck_after: Duration,
    shared: &Shared,
    stopped: &Receiver<()>,
) -> Option<End> {
    let mut last_sound = (Instant::now(), Duration::ZERO);
    loop {
        let waited = stopped.recv_timeout(TICK);
        if waited == Err(RecvTimeoutError::Disconnected) {
            return None;
        }
        if let Err(why) = recorder.take() {
            return Some(End::Failed(why));
        }
        if recorder.is_silenced() {
            return Some(End::Failed("your input sensitivity stopped working".into()));
        }
        let millis = u64::try_from(recorder.length().as_millis()).unwrap_or(u64::MAX);
        shared.millis.store(millis, Ordering::Relaxed);
        if waited.is_ok() {
            return Some(End::Stopped);
        }
        if recorder.is_full() {
            return Some(End::Full);
        }
        if shared.over.load(Ordering::Relaxed) {
            return Some(End::Failed(WENT_WRONG.into()));
        }
        if microphone.is_broken() {
            return Some(End::Failed("the microphone stopped".into()));
        }
        if recorder.length() > last_sound.1 {
            last_sound = (Instant::now(), recorder.length());
        } else if last_sound.0.elapsed() >= stuck_after {
            return Some(End::Failed("no sound came from the microphone".into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::NoiseSuppression;
    use yapp_protocol::voice_messages::Waveform;

    use super::super::pretend::{MAY_OPEN, Pretend};
    use super::*;
    use crate::mic_test::streams;

    fn pretending(pretend: Pretend) -> Devices {
        Devices {
            picked: streams::Devices {
                input: None,
                output: None,
                pretend: Some(pretend),
            },
            setup: NoiseSuppression::Off.into(),
        }
    }

    fn record(devices: Devices) -> Recording {
        Recording::start(devices, Duration::ZERO)
    }

    fn outcome(recording: &Recording) -> Outcome {
        let start = Instant::now();
        loop {
            if let Some(outcome) = recording.take_outcome() {
                return outcome;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "it never ended");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for(recording: &Recording, length: Duration) {
        let start = Instant::now();
        while recording.length() < length {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "it never got there"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait until so many hold what they share: the recording, its thread, and once the
    /// microphone is being opened what it gives its sound.
    fn wait_until_held_by(holders: usize, shared: &Arc<Shared>) {
        let start = Instant::now();
        while Arc::strong_count(shared) != holders {
            assert!(start.elapsed() < Duration::from_secs(20), "{holders}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn it_records_until_it_is_stopped() {
        let mut recording = record(pretending(Pretend::Speech));
        wait_for(&recording, Duration::from_millis(300));
        assert!(recording.take_level() > 0.0);
        recording.stop();
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Stopped);
        assert!(outcome.heard);
        let recorded = outcome.recorded.expect("a recording");
        assert!(recorded.length >= Duration::from_millis(300));
        assert_ne!(recorded.waveform, Waveform::FLAT);
    }

    #[test]
    fn what_was_said_before_the_microphone_went_is_kept() {
        let recording = record(pretending(Pretend::Unplug));
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Failed("the microphone stopped".into()));
        let recorded = outcome.recorded.expect("what was said");
        assert!(
            recorded.length > Duration::from_secs(2),
            "{:?}",
            recorded.length
        );
    }

    #[test]
    fn a_microphone_that_gives_nothing_is_noticed() {
        let mut recording = record(pretending(Pretend::Silent));
        wait_for(&recording, Duration::from_millis(100));
        recording.stop();
        assert!(!outcome(&recording).heard);

        let recording = record(pretending(Pretend::None));
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Failed("there's no microphone".into()));
        assert!(outcome.recorded.is_none());
    }

    /// Better than going on with silence, as nobody would know until they hear it.
    #[test]
    fn a_line_of_yours_that_fails_ends_it_and_says_why() {
        let outcome = outcome(&record(pretending(Pretend::LineFails)));
        let End::Failed(why) = outcome.end else {
            panic!("{outcome:?}");
        };
        assert!(why.contains("input sensitivity"), "{why}");
    }

    /// One that never says a word, not even silence, is closed rather than left open.
    #[test]
    fn a_microphone_that_is_stuck_is_given_up() {
        let recording = record(pretending(Pretend::Stuck));
        let outcome = outcome(&recording);
        let End::Failed(why) = outcome.end else {
            panic!("{outcome:?}");
        };
        assert!(why.contains("no sound came"), "{why}");
        assert!(outcome.recorded.is_none());
    }

    #[test]
    fn a_microphone_that_is_closed_is() {
        let opened = Pretend::Speech.open_microphone(|_, _| {});
        let running = opened.expect("a pretend microphone");
        let is_open = running.is_open();
        assert!(is_open());
        assert!(close(Stream::MadeUp(running), Arc::default()));
        assert!(!is_open());
    }

    /// One that never finishes opening: Stop ends it soon, and without Stop it's given up.
    #[test]
    fn a_microphone_that_never_opens_is_given_up() {
        for stop in [true, false] {
            let mut recording = record(pretending(Pretend::Hanging));
            // Stopped before it opens anything, it would simply have stopped.
            wait_until_held_by(3, &recording.shared);
            let start = Instant::now();
            let mut looks = (1..).map(|n| start + Duration::from_millis(n * 100));
            for now in looks.by_ref().take(20) {
                recording.look(now);
                assert!(recording.take_outcome().is_none(), "it may still open");
            }
            if stop {
                recording.stop();
            }
            let wait = if stop { STOPS_WITHIN } else { HANGS_AFTER };
            let mut ended = None;
            for now in looks.take(wait.as_millis() as usize / 100) {
                recording.look(now);
                ended = ended.or(recording.take_outcome());
                // As the app would: pressing it again gains nothing, nor loses it.
                if stop {
                    recording.stop();
                }
            }
            let outcome = ended.expect("given up");
            assert_eq!(
                outcome.end,
                End::Failed("the microphone didn't start".into())
            );
        }
    }

    /// One that opens once the recording is over hears nothing, and closes.
    #[test]
    fn a_microphone_that_opens_too_late_closes_again() {
        let recording = record(pretending(Pretend::Late));
        let shared = recording.shared.clone();
        // This test holds it too.
        wait_until_held_by(4, &shared);
        drop(recording);
        MAY_OPEN.store(true, Ordering::Relaxed);
        wait_until_held_by(1, &shared);
        assert!(!shared.heard.load(Ordering::Relaxed));
        assert_eq!(shared.loudest.load(Ordering::Relaxed), 0);
    }

    /// Three seconds to open and three and a half to its first sound are fine.
    #[test]
    fn it_waits_as_long_again_once_the_microphone_has_opened() {
        let mut recording = record(pretending(Pretend::Hanging));
        let start = Instant::now();
        let nearly = HANGS_AFTER.as_millis() as u64 / 100 - 1;
        let look = |recording: &mut Recording, at: u64| {
            recording.look(start + Duration::from_millis(at * 100));
            recording.take_outcome().is_some()
        };
        assert!((1..=nearly).all(|at| !look(&mut recording, at)));
        recording.shared.opened.store(true, Ordering::Relaxed);
        assert!((1..=nearly).all(|at| !look(&mut recording, nearly + at)));
        assert!((1..=3).any(|at| look(&mut recording, 2 * nearly + at)));
    }

    /// Parts of it are missed, as with any sound that comes too fast, but it goes on, and
    /// ends when it's told to.
    #[test]
    fn a_computer_too_slow_to_encode_it_keeps_what_it_has() {
        let mut recording = record(pretending(Pretend::SlowToEncode));
        wait_for(&recording, Duration::from_millis(200));
        recording.stop();
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Stopped);
        let recorded = outcome.recorded.expect("what was said");
        assert!(recorded.length >= Duration::from_millis(200));
    }

    /// Its thread got no turn for that long: it ends, and what was said isn't thrown away.
    #[test]
    fn one_that_stops_growing_ends_and_keeps_what_was_said() {
        let mut recording = record(pretending(Pretend::Speech));
        wait_for(&recording, Duration::from_millis(300));
        // All these looks come within the thread's next few turns.
        let start = Instant::now();
        let gave_up = (1..10_000).any(|at| {
            recording.look(start + Duration::from_millis(at * 100));
            recording.shared.over.load(Ordering::Relaxed) || recording.shared.lock().is_some()
        });
        assert!(gave_up);
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Failed(WENT_WRONG.into()));
        let recorded = outcome.recorded.expect("what was said");
        assert!(recorded.length >= Duration::from_millis(300));
    }

    /// Also when its thread never comes back to finish it.
    #[test]
    fn one_that_never_finishes_is_given_up() {
        let mut recording = record(pretending(Pretend::Hanging));
        recording.shared.opened.store(true, Ordering::Relaxed);
        recording.shared.millis.store(300, Ordering::Relaxed);
        let start = Instant::now();
        let mut looks = (0..).map(|at| start + Duration::from_millis(at * 100));
        let mut ends_within = |wait: Duration| {
            looks
                .by_ref()
                .take(wait.as_millis() as usize / 100 + 2)
                .any(|now| {
                    recording.look(now);
                    recording.shared.lock().is_some()
                })
        };
        assert!(!ends_within(HANGS_AFTER), "it may still finish");
        assert!(ends_within(FINISHES_WITHIN));
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Failed(WENT_WRONG.into()));
        assert!(!outcome.closed);
    }

    /// Whatever fails on the way, what was said before is there.
    #[test]
    fn a_panic_ends_it_and_keeps_what_was_said() {
        let outcome_of = |pretend| outcome(&record(pretending(pretend)));
        let went_wrong = End::Failed(WENT_WRONG.into());
        let opening = outcome_of(Pretend::Panicking);
        assert_eq!(opening.end, went_wrong);
        assert!(opening.recorded.is_none());
        let later = outcome_of(Pretend::PanickingLater);
        assert_eq!(later.end, went_wrong);
        assert!(!later.recorded.expect("what was said").length.is_zero());
    }

    #[test]
    fn a_microphone_that_never_closes_keeps_what_was_said() {
        let mut recording = record(pretending(Pretend::Unclosing));
        wait_for(&recording, Duration::from_millis(100));
        recording.stop();
        let outcome = outcome(&recording);
        assert_eq!((&outcome.end, outcome.closed), (&End::Stopped, false));
        assert!(recording.microphone().upgrade().is_some(), "in use still");
        let recorded = outcome.recorded.expect("what was said");
        assert!(recorded.length >= Duration::from_millis(100));
        // It gives sound still, and nothing takes it. A second has more than a pause.
        recording.take_level();
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(recording.take_level(), 0.0);
    }

    /// While a call's last sound fades, nothing is open yet.
    #[test]
    fn it_can_wait_before_the_microphone_opens() {
        let mut recording = Recording::start(pretending(Pretend::Speech), Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(100));
        assert!(recording.length().is_zero() && !recording.heard_anything());
        recording.stop();
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Stopped);
        assert!(outcome.recorded.is_none());
    }

    #[test]
    fn no_real_microphone_opens_in_a_test() {
        let mut real = pretending(Pretend::Speech);
        real.picked.pretend = None;
        let outcome = outcome(&record(real));
        assert!(matches!(outcome.end, End::Failed(_)));
    }
}
