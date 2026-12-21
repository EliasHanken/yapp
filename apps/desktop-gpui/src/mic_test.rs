//! The microphone test on the Voice settings page: a live level while the page is open,
//! of what others would hear (through the noise suppression you picked), with what the
//! microphone itself hears faintly behind it; and "Test my mic", which plays you
//! yourself, live, as a call sends you. Both follow as you pick another preset.
//!
//! The level and what you hear go through the call's own processing chain
//! ([`yapp_media_livekit::meter`], [`yapp_media_livekit::monitor`]): a call's device
//! module can't be listened to outside a room, so the microphone is opened here, and
//! its audio run through that chain. The chain runs only while the page is open, as
//! much as it does in a call.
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
    /// their order is the numbers'): of what others would hear.
    peak: AtomicU32,
    /// The same, of what the microphone itself heard.
    raw_peak: AtomicU32,
    /// Whether the microphone has given anything but silence. A microphone the system
    /// won't let us have gives silence, not an error.
    heard: AtomicBool,
    /// Whether the microphone is the one asked for (`false`: not found by name, and
    /// the system default stands in).
    as_asked: AtomicBool,
    /// What the microphone records at, in Hz, as last opened (0 until then).
    rate: AtomicU32,
    /// Set by the thread, read by the page; never by the audio callbacks.
    status: Mutex<Option<Status>>,
}

impl Shared {
    fn take_levels(&self) -> Levels {
        let take = |peak: &AtomicU32| level::db(f32::from_bits(peak.swap(0, Ordering::Relaxed)));
        Levels {
            heard: take(&self.peak),
            raw: take(&self.raw_peak),
        }
    }
}

/// The microphone, open for the test. Dropping it closes it at once.
pub struct MicTest {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Event>,
}

impl MicTest {
    /// Opens the microphone `input` (by name; `None` is the system default), its level
    /// shown through `preset`, to play you back on the speakers `output`.
    pub fn start(
        input: Option<String>,
        output: Option<String>,
        preset: NoiseSuppression,
    ) -> MicTest {
        let shared = Arc::new(Shared::default());
        shared.as_asked.store(true, Ordering::Relaxed);
        let (commands, rx) = mpsc::channel();
        set_status(&shared, Status::Starting);
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-mic-test".into())
                .spawn(move || run(&shared, input, output, preset, &rx))
        };
        if let Err(e) = thread {
            set_status(
                &shared,
                Status::Failed(format!("couldn't start: {e}").into()),
            );
        }
        MicTest { shared, commands }
    }

    /// The loudest since this was last asked, in dBFS.
    pub fn take_levels(&self) -> Levels {
        self.shared.take_levels()
    }

    /// Whether the microphone has given any sound at all yet.
    pub fn heard_anything(&self) -> bool {
        self.shared.heard.load(Ordering::Relaxed)
    }

    pub fn is_as_asked(&self) -> bool {
        self.shared.as_asked.load(Ordering::Relaxed)
    }

    /// What the microphone records at, in Hz, once it's open: 16 kHz or below is a
    /// headset in its call mode (client-core's `Bluetooth`).
    pub fn mic_rate(&self) -> Option<u32> {
        Some(self.shared.rate.load(Ordering::Relaxed)).filter(|&rate| rate > 0)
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

/// How loud, in dBFS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    /// What others would hear: after the call's processing.
    pub heard: f32,
    /// What the microphone itself heard.
    pub raw: f32,
}

/// What's open: the microphone, the chain its level (and what plays) goes through, and
/// while you hear yourself, the speakers.
struct Open {
    mic: Stream,
    /// Steers the chain. None if it couldn't be had: the level is then the
    /// microphone's own.
    chain: Option<Monitor>,
    playing: Option<(Stream, Through)>,
}

/// The test's thread: open the microphone, then follow commands until the test is
/// dropped. Everything it opened closes as it returns.
fn run(
    shared: &Arc<Shared>,
    input: Option<String>,
    output: Option<String>,
    preset: NoiseSuppression,
    commands: &Receiver<Event>,
) {
    let mic = match streams::input(input.as_deref()) {
        Ok(mic) => mic,
        Err(e) => return failed(shared, &e),
    };
    shared.as_asked.store(mic.as_asked, Ordering::Relaxed);
    let mut open = match listen(&mic, preset, shared) {
        Ok(open) => open,
        Err(e) => return failed(shared, &e),
    };
    set_status(shared, Status::Listening);
    let mut session = Session::Listening { preset };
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
                            session = Session::Listening { preset };
                            set_status(shared, Status::MonitorFailed(why.into()));
                            match listen(&mic, preset, shared) {
                                Ok(open) => open,
                                Err(e) => return failed(shared, &e),
                            }
                        }
                    };
                }
                Some(Action::Close) => {
                    drop(open);
                    open = match listen(&mic, session.preset(), shared) {
                        Ok(open) => open,
                        Err(e) => return failed(shared, &e),
                    };
                    set_status(shared, Status::Listening);
                }
                Some(Action::Switch(preset)) => {
                    if let Some(chain) = &open.chain {
                        chain.set_preset(preset);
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
            .is_some_and(|(speakers, _)| speakers.is_broken());
        if stopped {
            session = Session::Listening {
                preset: session.preset(),
            };
            open.playing = None;
            set_status(shared, Status::MonitorFailed("the speakers stopped".into()));
        }
        let hearing = open.chain.as_mut().map(Monitor::tick);
        if let (Some(hearing), Some((_, through))) = (hearing, &open.playing) {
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

/// The microphone open for its level alone, through `preset`.
fn listen(mic: &Picked, preset: NoiseSuppression, shared: &Arc<Shared>) -> Result<Open, String> {
    shared.rate.store(mic.rate, Ordering::Relaxed);
    let (chain, mut feed) = match yapp_media_livekit::meter(preset, mic.rate) {
        Ok((chain, feed)) => (Some(chain), Some(feed)),
        Err(why) => {
            log::warn!("mic test: the meter shows the microphone as it is: {why}");
            (None, None)
        }
    };
    let shared = shared.clone();
    let mic = mic.open_input(move |data, channels| {
        let raw = level::peak(data);
        let heard = feed.as_mut().map_or(raw, |feed| feed.hear(data, channels));
        note_level(&shared, raw, heard);
    })?;
    Ok(Open {
        mic,
        chain,
        playing: None,
    })
}

/// The microphone open with the monitor in its callback, playing on `output` through
/// `preset`. Refused (and why) if the speakers can't be had.
fn monitored(
    mic: &Picked,
    output: Option<&str>,
    preset: NoiseSuppression,
    shared: &Arc<Shared>,
) -> Result<Open, String> {
    shared.rate.store(mic.rate, Ordering::Relaxed);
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
        chain: Some(monitor),
        playing: Some((speakers, through)),
    })
}

/// From the microphone's callback: `raw` is the loudest it heard, `heard` the loudest
/// of what came out of the chain (what others would hear).
fn note_level(shared: &Shared, raw: f32, heard: f32) {
    shared.peak.fetch_max(heard.to_bits(), Ordering::Relaxed);
    shared.raw_peak.fetch_max(raw.to_bits(), Ordering::Relaxed);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_is_what_others_hear_with_the_microphones_own_behind_it() {
        let shared = Shared::default();
        // Two callbacks: noise the chain took most of out, then a little louder.
        note_level(&shared, 0.5, 0.05);
        note_level(&shared, 0.25, 0.1);
        let levels = shared.take_levels();
        assert!((levels.heard - level::db(0.1)).abs() < 0.01, "{levels:?}");
        assert!((levels.raw - level::db(0.5)).abs() < 0.01, "{levels:?}");
        assert!(shared.heard.load(Ordering::Relaxed));
        let quiet = shared.take_levels();
        assert_eq!(
            (quiet.heard, quiet.raw),
            (level::FLOOR_DB, level::FLOOR_DB),
            "taken"
        );
    }

    #[test]
    fn silence_out_of_the_chain_still_counts_as_the_microphone_giving_sound() {
        let shared = Shared::default();
        note_level(&shared, 0.0, 0.0);
        assert!(
            !shared.heard.load(Ordering::Relaxed),
            "a microphone we may not have"
        );
        note_level(&shared, 0.2, 0.0);
        assert!(
            shared.heard.load(Ordering::Relaxed),
            "the chain took it all out"
        );
    }
}
