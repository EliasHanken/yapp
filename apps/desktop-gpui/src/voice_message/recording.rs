//! Recording a voice message, on a thread of its own. The microphone opens as a
//! [`Recording`] starts, and closes when it's stopped, dropped, five minutes long or gives
//! nothing at all.
//! The sound stays in this process's memory.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use yapp_media_livekit::clips::{Recorded, recorder};

use super::devices::{Devices, Open};

/// How often what was heard is encoded: far less than the second its queue holds.
const TICK: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 50 });
/// A microphone that gives nothing for this long, not even silence, is stuck. Longer than
/// a Bluetooth one takes to begin.
const STUCK_AFTER: Duration = Duration::from_millis(if cfg!(test) { 2_000 } else { 5_000 });

/// What became of a recording.
#[derive(Debug)]
pub(super) struct Outcome {
    /// What was recorded; `None` if nothing was.
    pub(super) recorded: Option<Recorded>,
    /// Whether the microphone gave anything but silence. One the system won't let us
    /// have gives silence, not an error.
    pub(super) heard: bool,
    pub(super) end: End,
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
    outcome: Mutex<Option<Outcome>>,
}

/// A recording under way. Dropping it closes the microphone and forgets the sound.
pub(super) struct Recording {
    shared: Arc<Shared>,
    stop: Sender<()>,
}

impl Recording {
    /// Record with `devices`, whose microphone opens after `wait`.
    pub(super) fn start(devices: Devices, wait: Duration) -> Recording {
        let shared = Arc::new(Shared::default());
        let (stop, stopped) = mpsc::channel();
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-voice-message".into())
                .spawn(move || {
                    if let Some(outcome) = run(&devices, wait, &shared, &stopped) {
                        shared.end(outcome);
                    }
                })
        };
        if let Err(e) = thread {
            shared.end(failed(e.to_string()));
        }
        Recording { shared, stop }
    }

    /// Stop: [`Self::take_outcome`] has the recording a moment later.
    pub(super) fn stop(&self) {
        let _ = self.stop.send(());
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
    }
}

/// Do `finish` once the microphone is closed: nothing more is heard than was asked for.
fn closed_first<T>(microphone: Open, finish: impl FnOnce() -> T) -> T {
    drop(microphone);
    finish()
}

/// The thread: record until something ends it. `None` once nobody wants it any more.
fn run(
    devices: &Devices,
    wait: Duration,
    shared: &Arc<Shared>,
    stopped: &Receiver<()>,
) -> Option<Outcome> {
    match stopped.recv_timeout(wait) {
        Ok(()) => {
            return Some(Outcome {
                recorded: None,
                heard: false,
                end: End::Stopped,
            });
        }
        Err(RecvTimeoutError::Disconnected) => return None,
        Err(RecvTimeoutError::Timeout) => {}
    }
    let mut made = None;
    let opened = devices.open_microphone(|rate| {
        #[cfg_attr(not(test), expect(unused_mut))]
        let (mut recorder, mut feed) = recorder(devices.preset, rate)?;
        #[cfg(test)]
        if devices.pretend == Some(super::pretend::Pretend::NearlyFull) {
            let nearly = yapp_protocol::voice_messages::LONGEST - Duration::from_secs(1);
            recorder.pretend_recorded(nearly)?;
        }
        made = Some(recorder);
        let shared = shared.clone();
        Ok(move |sound: &[f32], channels: usize| {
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
    let mut last_sound = (Instant::now(), Duration::ZERO);
    let end = loop {
        let waited = stopped.recv_timeout(TICK);
        if waited == Err(RecvTimeoutError::Disconnected) {
            return None;
        }
        if let Err(why) = recorder.take() {
            break End::Failed(why);
        }
        let millis = u64::try_from(recorder.length().as_millis()).unwrap_or(u64::MAX);
        shared.millis.store(millis, Ordering::Relaxed);
        if waited.is_ok() {
            break End::Stopped;
        }
        if recorder.is_full() {
            break End::Full;
        }
        if microphone.is_broken() {
            break End::Failed("the microphone stopped".into());
        }
        if recorder.length() > last_sound.1 {
            last_sound = (Instant::now(), recorder.length());
        } else if last_sound.0.elapsed() >= STUCK_AFTER {
            break End::Failed("no sound came from the microphone".into());
        }
    };
    Some(match closed_first(microphone, || recorder.finish()) {
        Ok(recorded) => Outcome {
            recorded,
            heard: shared.heard.load(Ordering::Relaxed),
            end,
        },
        Err(why) => failed(why),
    })
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::NoiseSuppression;
    use yapp_protocol::voice_messages::Waveform;

    use super::super::pretend::Pretend;
    use super::*;

    fn pretending(pretend: Pretend) -> Devices {
        Devices {
            input: None,
            output: None,
            preset: NoiseSuppression::Off,
            pretend: Some(pretend),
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

    #[test]
    fn it_records_until_it_is_stopped() {
        let recording = record(pretending(Pretend::Speech));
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
        let recording = record(pretending(Pretend::Silent));
        wait_for(&recording, Duration::from_millis(100));
        recording.stop();
        assert!(!outcome(&recording).heard);

        let recording = record(pretending(Pretend::None));
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Failed("there's no microphone".into()));
        assert!(outcome.recorded.is_none());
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
    fn the_microphone_closes_before_the_recording_is_finished() {
        let opened = Pretend::Speech.open_microphone(|_, _| {});
        let running = opened.expect("a pretend microphone");
        let is_open = running.is_open();
        assert!(is_open());
        assert!(!closed_first(Open::Pretend(running), is_open));
    }

    /// While a call's last sound fades, nothing is open yet.
    #[test]
    fn it_can_wait_before_the_microphone_opens() {
        let recording = Recording::start(pretending(Pretend::Speech), Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(100));
        assert!(recording.length().is_zero() && !recording.heard_anything());
        recording.stop();
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Stopped);
        assert!(outcome.recorded.is_none());
    }

    #[test]
    fn no_real_microphone_opens_in_a_test() {
        let real = Devices {
            pretend: None,
            ..pretending(Pretend::Speech)
        };
        let outcome = outcome(&record(real));
        assert!(matches!(outcome.end, End::Failed(_)));
    }
}
