//! The microphone test on the Voice settings page: a live level from the microphone
//! while the page is open, and "Check my mic", which records a few seconds and plays
//! them back.
//!
//! It hears the raw microphone, not what a call sends: calls run the microphone through
//! LiveKit's device module, with echo cancellation, noise suppression and gain, and
//! that module can't be listened to outside a room. The page says so.
//!
//! A [`MicTest`] opens the microphone when it's made and closes it when it's dropped:
//! the page makes one when it opens and drops it when it closes, so the microphone is
//! open only then (opening it is what asks the system for permission, the first time).
//! One thread owns the streams; dropping the test ends it.

mod clip;
pub mod level;
mod streams;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use clip::{Player, Recording};
use streams::Stream;

/// How long "Check my mic" records.
pub const CHECK_LENGTH: Duration = Duration::from_secs(5);

/// How often the thread looks at how the check is going.
const TICK: Duration = Duration::from_millis(50);

/// What the test is doing.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Opening the microphone.
    Starting,
    /// Showing the level.
    Listening,
    /// Recording for the check; how far along, from 0 to 1.
    Recording(f32),
    /// Playing the recording back; how far along.
    Playing(f32),
    /// Showing the level, but the last check couldn't be played back: why.
    CheckFailed(String),
    /// The microphone couldn't be opened, or stopped: why.
    Failed(String),
}

/// What the page asks of the test's thread.
enum Command {
    Check,
}

/// What the streams and the page share.
#[derive(Default)]
struct Shared {
    /// The loudest sample since the page last looked, as `f32` bits (non-negative, so
    /// their order is the numbers').
    peak: AtomicU32,
    /// Whether the microphone has given anything but silence. A microphone the system
    /// won't let us have gives silence, not an error.
    heard: AtomicBool,
    /// While checking: the recording being made.
    recording: Mutex<Option<Recording>>,
    status: Mutex<Option<Status>>,
}

/// The microphone, open for the test. Dropping it closes it at once.
pub struct MicTest {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    /// Whether the microphone is the one asked for (`false`: it wasn't found, and the
    /// system default stands in).
    as_asked: Arc<AtomicBool>,
}

impl MicTest {
    /// Opens the microphone `input` (by name; `None` is the system default), to play
    /// checks on the speakers `output`.
    pub fn start(input: Option<String>, output: Option<String>) -> MicTest {
        let shared = Arc::new(Shared::default());
        let as_asked = Arc::new(AtomicBool::new(true));
        let (commands, rx) = mpsc::channel();
        set_status(&shared, Status::Starting);
        let thread = {
            let (shared, as_asked) = (shared.clone(), as_asked.clone());
            std::thread::Builder::new()
                .name("yapp-mic-test".into())
                .spawn(move || run(&shared, &as_asked, input, output, &rx))
        };
        if let Err(e) = thread {
            set_status(&shared, Status::Failed(format!("couldn't start: {e}")));
        }
        MicTest {
            shared,
            commands,
            as_asked,
        }
    }

    /// The loudest the microphone was since this was last asked, in dBFS.
    pub fn take_peak_db(&self) -> f32 {
        let bits = self.shared.peak.swap(0, Ordering::Relaxed);
        level::db(f32::from_bits(bits))
    }

    /// Whether the microphone has given any sound at all yet.
    pub fn heard_anything(&self) -> bool {
        self.shared.heard.load(Ordering::Relaxed)
    }

    pub fn is_as_asked(&self) -> bool {
        self.as_asked.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> Status {
        lock(&self.shared.status)
            .clone()
            .unwrap_or(Status::Starting)
    }

    /// Record [`CHECK_LENGTH`], then play it back. Ignored while a check runs.
    pub fn check(&self) {
        let _ = self.commands.send(Command::Check);
    }
}

/// The test's thread: open the microphone, then follow commands until the test is
/// dropped. Everything it opened closes as it returns.
fn run(
    shared: &Arc<Shared>,
    as_asked: &AtomicBool,
    input: Option<String>,
    output: Option<String>,
    commands: &Receiver<Command>,
) {
    let mic = {
        let shared = shared.clone();
        streams::open_input(input.as_deref(), move |data, channels| {
            hear(&shared, data, channels)
        })
    };
    let mic = match mic {
        Ok(mic) => mic,
        Err(e) => {
            log::warn!("mic test: couldn't open the microphone: {e}");
            set_status(shared, Status::Failed(e));
            return;
        }
    };
    as_asked.store(mic.as_asked, Ordering::Relaxed);
    set_status(shared, Status::Listening);
    let mut playing: Option<(Stream, Arc<Mutex<Player>>)> = None;
    loop {
        match commands.recv_timeout(TICK) {
            Ok(Command::Check) => {
                let idle = playing.is_none() && lock(&shared.recording).is_none();
                if idle {
                    *lock(&shared.recording) = Some(Recording::new(mic.rate, CHECK_LENGTH));
                    set_status(shared, Status::Recording(0.0));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if mic.is_broken() {
            set_status(shared, Status::Failed("the microphone stopped".into()));
            return;
        }
        let done = {
            let mut recording = lock(&shared.recording);
            if let Some(r) = recording.as_ref() {
                set_status(shared, Status::Recording(r.progress()));
            }
            match recording.as_ref().is_some_and(Recording::is_full) {
                true => recording.take(),
                false => None,
            }
        };
        if let Some(done) = done {
            playing = play(done, output.as_deref(), shared);
        }
        if let Some((speakers, player)) = &playing {
            let (progress, over) = {
                let player = lock(player);
                (player.progress(), player.is_done())
            };
            set_status(shared, Status::Playing(progress));
            if over || speakers.is_broken() {
                playing = None;
                set_status(shared, Status::Listening);
            }
        }
    }
}

/// Starts playing `done` on the speakers `output`; `None` (and why, in the status) if
/// they couldn't be opened.
fn play(
    done: Recording,
    output: Option<&str>,
    shared: &Shared,
) -> Option<(Stream, Arc<Mutex<Player>>)> {
    let clip = done.into_clip();
    let mut made = None;
    let speakers = streams::open_output(output, |rate| {
        let player = Arc::new(Mutex::new(Player::new(clip, rate)));
        made = Some(player.clone());
        move |out: &mut [f32], channels| lock(&player).fill(out, channels)
    });
    match (speakers, made) {
        (Ok(speakers), Some(player)) => Some((speakers, player)),
        (Err(e), _) => {
            log::warn!("mic test: couldn't open the speakers: {e}");
            set_status(shared, Status::CheckFailed(e));
            None
        }
        (Ok(_), None) => None,
    }
}

/// The microphone's callback: note the level, and record while checking.
fn hear(shared: &Shared, data: &[f32], channels: usize) {
    let peak = level::peak(data);
    shared.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
    if peak > 0.0 {
        shared.heard.store(true, Ordering::Relaxed);
    }
    if let Some(recording) = lock(&shared.recording).as_mut() {
        recording.push(data, channels);
    }
}

fn set_status(shared: &Shared, status: Status) {
    *lock(&shared.status) = Some(status);
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // Nothing here holds an invariant a panic midway could break.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
