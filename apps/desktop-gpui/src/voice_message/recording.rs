//! Recording a voice message, on a thread of its own. The microphone opens as a
//! [`Recording`] starts, and closes when it's stopped, dropped or five minutes long.
//! The sound stays in this process's memory.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use yapp_media_livekit::clips::{Recorded, recorder};

use super::devices::Devices;

/// How often what was heard is encoded: far less than the second its queue holds.
const TICK: Duration = Duration::from_millis(50);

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
    pub(super) fn start(devices: Devices) -> Recording {
        let shared = Arc::new(Shared::default());
        let (stop, stopped) = mpsc::channel();
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-voice-message".into())
                .spawn(move || {
                    if let Some(outcome) = run(&devices, &shared, &stopped) {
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

/// The thread: record until something ends it. `None` once nobody wants it any more.
fn run(devices: &Devices, shared: &Arc<Shared>, stopped: &Receiver<()>) -> Option<Outcome> {
    let mut made = None;
    let opened = devices.open_microphone(|rate| {
        let (recorder, mut feed) = recorder(devices.preset, rate)?;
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
    };
    // Closed before the rest: nothing more is heard than was asked for.
    drop(microphone);
    Some(match recorder.finish() {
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
    use std::time::Instant;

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
        let recording = Recording::start(pretending(Pretend::Speech));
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
        let recording = Recording::start(pretending(Pretend::Unplug));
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
        let recording = Recording::start(pretending(Pretend::Silent));
        wait_for(&recording, Duration::from_millis(100));
        recording.stop();
        assert!(!outcome(&recording).heard);

        let recording = Recording::start(pretending(Pretend::None));
        let outcome = outcome(&recording);
        assert_eq!(outcome.end, End::Failed("there's no microphone".into()));
        assert!(outcome.recorded.is_none());
    }

    #[test]
    fn no_real_microphone_opens_in_a_test() {
        let real = Devices {
            pretend: None,
            ..pretending(Pretend::Speech)
        };
        let outcome = outcome(&Recording::start(real));
        assert!(matches!(outcome.end, End::Failed(_)));
    }
}
