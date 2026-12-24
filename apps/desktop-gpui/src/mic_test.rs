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
#[cfg(any(test, debug_assertions))]
pub(crate) mod pretend;
pub mod session;
pub(crate) mod streams;
pub mod through;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use session::{Action, Event, Session};
use streams::{Devices, Picked, Stream};
use through::Through;
use yapp_client_core::call::{NoiseSuppression, VoiceLevel, VoiceSetup};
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
    /// Set by the thread, read by the page; never by the audio callbacks.
    status: Mutex<Option<Status>>,
    /// The line you set in Settings now, as the chain is to keep it.
    silent_below: Mutex<Option<i8>>,
    /// The microphone that's open and how loud you turned out to be at it, until the page
    /// takes it.
    learned: Mutex<Option<(String, VoiceLevel)>>,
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
    /// shown as `setup` has it, to play you back on the speakers `output`.
    pub fn start(input: Option<String>, output: Option<String>, setup: VoiceSetup) -> MicTest {
        #[cfg_attr(not(test), expect(unused_mut, reason = "tests change it"))]
        let mut devices = Devices::named(input, output);
        // Whatever test opens the page gets no microphone rather than a made-up one at work.
        #[cfg(test)]
        {
            devices.pretend = None;
        }
        MicTest::start_with(devices, setup)
    }

    fn start_with(devices: Devices, setup: VoiceSetup) -> MicTest {
        let shared = Arc::new(Shared::default());
        *lock(&shared.silent_below) = setup.silent_below;
        shared.as_asked.store(true, Ordering::Relaxed);
        let (commands, rx) = mpsc::channel();
        set_status(&shared, Status::Starting);
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-mic-test".into())
                .spawn(move || run(&shared, &devices, setup, &rx))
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

    pub fn status(&self) -> Status {
        // Cheap: the messages are shared, not copied.
        lock(&self.shared.status)
            .clone()
            .unwrap_or(Status::Starting)
    }

    /// Keep to this line from now on ([`VoiceSetup::silent_below`]).
    pub fn silent_below(&self, db: Option<i8>) {
        *lock(&self.shared.silent_below) = db;
    }

    /// How loud you turned out to be, if that's news, and the name of the microphone it's
    /// about: the one that opened, which may be a stand-in for the one asked for.
    pub fn take_learned(&self) -> Option<(String, VoiceLevel)> {
        lock(&self.shared.learned).take()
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
fn run(shared: &Arc<Shared>, devices: &Devices, mut setup: VoiceSetup, commands: &Receiver<Event>) {
    let mic = match devices.microphone() {
        Ok(mic) => mic,
        Err(e) => return failed(shared, &e),
    };
    shared.as_asked.store(mic.as_asked, Ordering::Relaxed);
    setup = mic.setup_there(setup);
    let mut open = match listen(&mic, setup, shared) {
        Ok(open) => open,
        Err(e) => return failed(shared, &e),
    };
    set_status(shared, Status::Listening);
    let mut session = Session::Listening {
        preset: setup.noise_suppression,
    };
    loop {
        let event = match commands.recv_timeout(TICK) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Event::Closed),
        };
        if let Some(event) = event {
            let (next, action) = session.step(event);
            session = next;
            setup.noise_suppression = session.preset();
            if event == Event::Closed {
                // The test was dropped: what's open closes as this returns.
                return;
            }
            match action {
                Some(Action::Open(preset)) => {
                    // The microphone opens anew with the monitor in its callback.
                    drop(open);
                    open = match monitored(&mic, devices, setup, shared) {
                        Ok(monitored) => monitored,
                        Err(why) => {
                            session = Session::Listening { preset };
                            set_status(shared, Status::MonitorFailed(why.into()));
                            match listen(&mic, setup, shared) {
                                Ok(open) => open,
                                Err(e) => return failed(shared, &e),
                            }
                        }
                    };
                }
                Some(Action::Close) => {
                    drop(open);
                    open = match listen(&mic, setup, shared) {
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
        let silent_below = *lock(&shared.silent_below);
        if let Some(chain) = &open.chain
            && silent_below != setup.silent_below
        {
            chain.silent_below(silent_below);
        }
        setup.silent_below = silent_below;
        let hearing = open.chain.as_mut().map(Monitor::tick);
        if let Some(level) = open.chain.as_mut().and_then(Monitor::learned) {
            // For the chain that opens next here, too.
            setup.level = Some(level);
            *lock(&shared.learned) = Some((mic.name.clone(), level));
        }
        if open.chain.as_ref().is_some_and(Monitor::is_silenced) {
            return failed(shared, "your input sensitivity stopped working");
        }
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

/// The microphone open for its level alone, as `setup` has it.
fn listen(mic: &Picked, setup: VoiceSetup, shared: &Arc<Shared>) -> Result<Open, String> {
    let (chain, mut feed) = match yapp_media_livekit::meter(setup, mic.rate) {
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

/// The microphone open with the monitor in its callback, playing on the speakers as `setup`
/// has it. Refused (and why) if the speakers can't be had.
fn monitored(
    mic: &Picked,
    devices: &Devices,
    setup: VoiceSetup,
    shared: &Arc<Shared>,
) -> Result<Open, String> {
    let speakers = devices.speakers()?;
    let through = Through::of(&speakers.name);
    let (mut monitor, mut feed, mut playback) =
        yapp_media_livekit::monitor(setup, mic.rate, speakers.rate)?;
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
    use std::time::Instant;

    use super::*;
    use pretend::Pretend;

    /// What a test at a made-up microphone comes to say, once `done` likes it.
    fn status_of(test: &MicTest, done: impl Fn(&Status) -> bool) -> Status {
        let start = Instant::now();
        loop {
            let status = test.status();
            if done(&status) || start.elapsed() > Duration::from_secs(20) {
                return status;
            }
            std::thread::sleep(TICK);
        }
    }

    fn at(pretend: Pretend) -> MicTest {
        pretend.in_this_test();
        MicTest::start_with(Devices::named(None, None), NoiseSuppression::Off.into())
    }

    #[test]
    fn a_made_up_microphone_shows_a_level_and_plays_you_back_into_nothing() {
        let test = at(Pretend::Speech);
        assert_eq!(
            status_of(&test, |s| *s != Status::Starting),
            Status::Listening
        );
        let start = Instant::now();
        while !test.heard_anything() {
            assert!(start.elapsed() < Duration::from_secs(20), "no sound");
            std::thread::sleep(TICK);
        }
        test.send(Event::Start(NoiseSuppression::Off));
        let heard = status_of(&test, |s| matches!(s, Status::Monitoring { .. }));
        assert!(matches!(heard, Status::Monitoring { .. }), "{heard:?}");
    }

    #[test]
    fn a_microphone_that_goes_away_is_said() {
        let test = at(Pretend::Unplug);
        let status = status_of(&test, |s| matches!(s, Status::Failed(_)));
        assert_eq!(status, Status::Failed("the microphone stopped".into()));
        let status = status_of(&at(Pretend::None), |s| *s != Status::Starting);
        assert_eq!(status, Status::Failed("there's no microphone".into()));
    }

    /// Without one standing in, a run that may touch no device gets none.
    #[test]
    fn the_real_ones_are_refused_where_they_may_not_be_touched() {
        let real = Devices {
            pretend: None,
            ..Devices::named(None, None)
        };
        assert!(real.microphone().is_err());
        assert!(real.speakers().is_err());
    }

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
