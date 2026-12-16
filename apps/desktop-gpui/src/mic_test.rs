//! The microphone test on the Voice settings page: a live level from the microphone
//! while the page is open, and "Test my mic", which plays you yourself, live, as a call
//! sends you: through the noise suppression you picked, switched as you pick another.
//!
//! What you hear goes through the call's own processing chain
//! ([`yapp_media_livekit::monitor`]): a call's device module can't be listened to
//! outside a room, so the microphone is opened here, and its audio run through that
//! chain on the way to the speakers.
//!
//! A [`MicTest`] opens the microphone when it's made and closes it when it's dropped:
//! the page makes one when it opens and drops it when it closes or the devices change,
//! so the microphone is open only then (opening it is what asks the system for
//! permission, the first time). One thread owns the streams; dropping the test ends it,
//! and what plays stops with it.
//!
//! The audio callbacks never lock or allocate: the level goes out through atomics, and
//! the monitor's two sides meet in a lock-free queue.

pub mod level;
pub mod session;
mod streams;
pub mod through;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use session::{Action, Event, Session};
use streams::{Picked, Stream};
use through::Through;
use yapp_client_core::call::NoiseSuppression;
use yapp_media_livekit::Monitor;

/// How often the thread looks at how the test is going.
const TICK: Duration = Duration::from_millis(50);

/// What the test is doing.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Opening the microphone.
    Starting,
    /// Showing the level.
    Listening,
    /// You hear yourself, through `hearing` (what runs: Standard while Strong falls
    /// back), on speakers judged `through`.
    Monitoring {
        hearing: NoiseSuppression,
        through: Through,
    },
    /// Showing the level, but the last test couldn't play you back: why.
    MonitorFailed(Arc<str>),
    /// The microphone couldn't be opened, or stopped: why.
    Failed(Arc<str>),
}

/// What the streams, the thread and the page share.
#[derive(Default)]
struct Shared {
    /// The loudest sample since the page last looked, as `f32` bits (non-negative, so
    /// their order is the numbers'): what you hear, while you hear yourself.
    peak: AtomicU32,
    /// Whether the microphone has given anything but silence. A microphone the system
    /// won't let us have gives silence, not an error.
    heard: AtomicBool,
    /// Whether the microphone is the one asked for (`false`: not found by name, and
    /// the system default stands in).
    as_asked: AtomicBool,
    /// Set by the thread, read by the page; never by the audio callbacks.
    status: Mutex<Option<Status>>,
}

/// The microphone, open for the test. Dropping it closes it at once.
pub struct MicTest {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Event>,
}

impl MicTest {
    /// Opens the microphone `input` (by name; `None` is the system default), to play
    /// you back on the speakers `output`.
    pub fn start(input: Option<String>, output: Option<String>) -> MicTest {
        let shared = Arc::new(Shared::default());
        shared.as_asked.store(true, Ordering::Relaxed);
        let (commands, rx) = mpsc::channel();
        set_status(&shared, Status::Starting);
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-mic-test".into())
                .spawn(move || run(&shared, input, output, &rx))
        };
        if let Err(e) = thread {
            set_status(
                &shared,
                Status::Failed(format!("couldn't start: {e}").into()),
            );
        }
        MicTest { shared, commands }
    }

    /// The loudest the microphone was since this was last asked, in dBFS: what you
    /// hear, while you hear yourself.
    pub fn take_peak_db(&self) -> f32 {
        let bits = self.shared.peak.swap(0, Ordering::Relaxed);
        level::db(f32::from_bits(bits))
    }

    /// Whether the microphone has given any sound at all yet.
    pub fn heard_anything(&self) -> bool {
        self.shared.heard.load(Ordering::Relaxed)
    }

    pub fn is_as_asked(&self) -> bool {
        self.shared.as_asked.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> Status {
        // Cheap: the messages are shared, not copied.
        lock(&self.shared.status)
            .clone()
            .unwrap_or(Status::Starting)
    }

    /// Tell the test's thread `event` ([`Session`] says what it does).
    pub fn send(&self, event: Event) {
        let _ = self.commands.send(event);
    }
}

/// What's open: the microphone, and while you hear yourself, the speakers and the
/// monitor steering what plays.
struct Open {
    mic: Stream,
    playing: Option<(Stream, Monitor, Through)>,
}

/// The test's thread: open the microphone, then follow commands until the test is
/// dropped. Everything it opened closes as it returns.
fn run(
    shared: &Arc<Shared>,
    input: Option<String>,
    output: Option<String>,
    commands: &Receiver<Event>,
) {
    let mic = match streams::input(input.as_deref()) {
        Ok(mic) => mic,
        Err(e) => return failed(shared, &e),
    };
    shared.as_asked.store(mic.as_asked, Ordering::Relaxed);
    let mut open = match listen(&mic, shared) {
        Ok(open) => open,
        Err(e) => return failed(shared, &e),
    };
    set_status(shared, Status::Listening);
    let mut session = Session::Listening;
    loop {
        let event = match commands.recv_timeout(TICK) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Event::Closed),
        };
        if let Some(event) = event {
            let (next, action) = session.step(event);
            session = next;
            if event == Event::Closed {
                // The test was dropped: what's open closes as this returns.
                return;
            }
            match action {
                Some(Action::Open(preset)) => {
                    // The microphone opens anew with the monitor in its callback.
                    drop(open);
                    open = match monitored(&mic, output.as_deref(), preset, shared) {
                        Ok(monitored) => monitored,
                        Err(why) => {
                            session = Session::Listening;
                            set_status(shared, Status::MonitorFailed(why.into()));
                            match listen(&mic, shared) {
                                Ok(open) => open,
                                Err(e) => return failed(shared, &e),
                            }
                        }
                    };
                }
                Some(Action::Close) => {
                    drop(open);
                    open = match listen(&mic, shared) {
                        Ok(open) => open,
                        Err(e) => return failed(shared, &e),
                    };
                    set_status(shared, Status::Listening);
                }
                Some(Action::Switch(preset)) => {
                    if let Some((_, monitor, _)) = &open.playing {
                        monitor.set_preset(preset);
                    }
                }
                None => {}
            }
        }
        if open.mic.is_broken() {
            return failed(shared, "the microphone stopped");
        }
        let stopped = open
            .playing
            .as_ref()
            .is_some_and(|(speakers, _, _)| speakers.is_broken());
        if stopped {
            session = Session::Listening;
            open.playing = None;
            set_status(shared, Status::MonitorFailed("the speakers stopped".into()));
        }
        if let Some((_, monitor, through)) = &mut open.playing {
            let hearing = monitor.tick();
            set_status(
                shared,
                Status::Monitoring {
                    hearing,
                    through: *through,
                },
            );
        }
    }
}

/// The microphone open for its level alone.
fn listen(mic: &Picked, shared: &Arc<Shared>) -> Result<Open, String> {
    let shared = shared.clone();
    let mic = mic.open_input(move |data, _| {
        let peak = level::peak(data);
        note_level(&shared, peak, peak);
    })?;
    Ok(Open { mic, playing: None })
}

/// The microphone open with the monitor in its callback, playing on `output` through
/// `preset`. Refused (and why) if the speakers can't be had.
fn monitored(
    mic: &Picked,
    output: Option<&str>,
    preset: NoiseSuppression,
    shared: &Arc<Shared>,
) -> Result<Open, String> {
    let speakers = streams::output(output)?;
    let through = Through::of(&speakers.name);
    let (mut monitor, mut feed, mut playback) =
        yapp_media_livekit::monitor(preset, mic.rate, speakers.rate)?;
    monitor.set_volume(through.volume());
    let speakers = speakers.open_output(move |out, channels| playback.play(out, channels))?;
    let shared_mic = shared.clone();
    let mic = mic.open_input(move |data, channels| {
        let heard = feed.hear(data, channels);
        note_level(&shared_mic, level::peak(data), heard);
    })?;
    let hearing = monitor.tick();
    set_status(shared, Status::Monitoring { hearing, through });
    Ok(Open {
        mic,
        playing: Some((speakers, monitor, through)),
    })
}

/// From the microphone's callback: `raw` is the loudest it heard, `shown` the loudest
/// of what the meter shows (what you hear, while you hear yourself).
fn note_level(shared: &Shared, raw: f32, shown: f32) {
    shared.peak.fetch_max(shown.to_bits(), Ordering::Relaxed);
    if raw > 0.0 {
        shared.heard.store(true, Ordering::Relaxed);
    }
}

fn failed(shared: &Shared, why: &str) {
    log::warn!("mic test: {why}");
    set_status(shared, Status::Failed(why.into()));
}

fn set_status(shared: &Shared, status: Status) {
    *lock(&shared.status) = Some(status);
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // Nothing here holds an invariant a panic midway could break.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
