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
//!
//! The audio callbacks never lock or allocate: the level goes out through atomics, a
//! recording through a bounded channel of fixed-size blocks (a full channel drops a
//! block rather than wait), and playback reports its progress through atomics.

mod check;
mod clip;
pub mod level;
mod streams;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use check::Checker;
use clip::Player;
use streams::Stream;

/// How long "Check my mic" records.
pub const CHECK_LENGTH: Duration = Duration::from_secs(5);

/// How often the thread looks at how the check is going.
const TICK: Duration = Duration::from_millis(50);

/// Mono samples in one recorded block.
const BLOCK: usize = 256;

/// Blocks the channel holds between the thread's looks: over a second at 48 kHz.
const BLOCKS: usize = 256;

/// Some mono samples: the first `.1` of `.0`.
type Block = ([f32; BLOCK], usize);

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
    CheckFailed(Arc<str>),
    /// The microphone couldn't be opened, or stopped: why.
    Failed(Arc<str>),
}

/// What the page asks of the test's thread.
enum Command {
    Check,
    Cancel,
}

/// What the streams, the thread and the page share.
#[derive(Default)]
struct Shared {
    /// The loudest sample since the page last looked, as `f32` bits (non-negative, so
    /// their order is the numbers').
    peak: AtomicU32,
    /// Whether the microphone has given anything but silence. A microphone the system
    /// won't let us have gives silence, not an error.
    heard: AtomicBool,
    /// Whether the microphone's callback sends what it hears to be recorded.
    recording: AtomicBool,
    /// Whether the microphone is the one asked for (`false`: not found by name, and
    /// the system default stands in).
    as_asked: AtomicBool,
    /// Set by the thread, read by the page; never by the audio callbacks.
    status: Mutex<Option<Status>>,
}

/// Playback's progress, from its callback.
#[derive(Default)]
struct Progress {
    /// From 0 to 1, as `f32` bits.
    done: AtomicU32,
    over: AtomicBool,
}

/// The microphone, open for the test. Dropping it closes it at once.
pub struct MicTest {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Command>,
}

impl MicTest {
    /// Opens the microphone `input` (by name; `None` is the system default), to play
    /// checks on the speakers `output`.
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
        self.shared.as_asked.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> Status {
        // Cheap: the messages are shared, not copied.
        lock(&self.shared.status)
            .clone()
            .unwrap_or(Status::Starting)
    }

    /// Record [`CHECK_LENGTH`], then play it back. Ignored while a check runs.
    pub fn check(&self) {
        let _ = self.commands.send(Command::Check);
    }

    /// Stop a running check and throw away what it recorded.
    pub fn cancel(&self) {
        let _ = self.commands.send(Command::Cancel);
    }
}

/// The test's thread: open the microphone, then follow commands until the test is
/// dropped. Everything it opened closes as it returns.
fn run(
    shared: &Arc<Shared>,
    input: Option<String>,
    output: Option<String>,
    commands: &Receiver<Command>,
) {
    let (blocks, recorded) = mpsc::sync_channel::<Block>(BLOCKS);
    let mic = {
        let shared = shared.clone();
        let mut block: Block = ([0.0; BLOCK], 0);
        streams::open_input(input.as_deref(), move |data, channels| {
            hear(&shared, data, channels, &mut block, &blocks)
        })
    };
    let mic = match mic {
        Ok(mic) => mic,
        Err(e) => {
            log::warn!("mic test: couldn't open the microphone: {e}");
            set_status(shared, Status::Failed(e.into()));
            return;
        }
    };
    shared.as_asked.store(mic.as_asked, Ordering::Relaxed);
    set_status(shared, Status::Listening);
    let mut checker = Checker::default();
    let mut playing: Option<(Stream, Arc<Progress>)> = None;
    loop {
        match commands.recv_timeout(TICK) {
            Ok(Command::Check) => {
                if checker.start(mic.rate, CHECK_LENGTH) {
                    drain(&recorded, |_| {});
                    shared.recording.store(true, Ordering::Relaxed);
                }
            }
            Ok(Command::Cancel) => {
                shared.recording.store(false, Ordering::Relaxed);
                checker.cancel();
                playing = None;
                drain(&recorded, |_| {});
                set_status(shared, Status::Listening);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if mic.is_broken() {
            set_status(shared, Status::Failed("the microphone stopped".into()));
            return;
        }
        let mut clip = None;
        drain(&recorded, |(samples, n)| {
            if clip.is_none() {
                clip = checker.hear(&samples[..n]);
            }
        });
        if let Some(progress) = checker.progress() {
            set_status(shared, Status::Recording(progress));
        }
        if let Some(clip) = clip {
            shared.recording.store(false, Ordering::Relaxed);
            playing = play(clip, output.as_deref(), shared);
            if playing.is_none() {
                checker.played();
            }
        }
        if let Some((speakers, progress)) = &playing {
            let done = f32::from_bits(progress.done.load(Ordering::Relaxed));
            set_status(shared, Status::Playing(done));
            if progress.over.load(Ordering::Relaxed) || speakers.is_broken() {
                playing = None;
                checker.played();
                set_status(shared, Status::Listening);
            }
        }
    }
}

/// Hands each block waiting in `recorded` to `each`.
fn drain(recorded: &Receiver<Block>, mut each: impl FnMut(Block)) {
    loop {
        match recorded.try_recv() {
            Ok(block) => each(block),
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => return,
        }
    }
}

/// Starts playing `clip` on the speakers `output`; `None` (and why, in the status) if
/// they couldn't be opened.
fn play(
    clip: clip::Clip,
    output: Option<&str>,
    shared: &Shared,
) -> Option<(Stream, Arc<Progress>)> {
    let progress = Arc::new(Progress::default());
    let reports = progress.clone();
    let speakers = streams::open_output(output, |rate| {
        let mut player = Player::new(clip, rate);
        move |out: &mut [f32], channels| {
            player.fill(out, channels);
            reports
                .done
                .store(player.progress().to_bits(), Ordering::Relaxed);
            reports.over.store(player.is_done(), Ordering::Relaxed);
        }
    });
    match speakers {
        Ok(speakers) => Some((speakers, progress)),
        Err(e) => {
            log::warn!("mic test: couldn't open the speakers: {e}");
            set_status(shared, Status::CheckFailed(e.into()));
            None
        }
    }
}

/// The microphone's callback, on the audio thread: note the level, and while recording,
/// send what's heard, mixed to one channel, in blocks. Never waits.
fn hear(
    shared: &Shared,
    data: &[f32],
    channels: usize,
    block: &mut Block,
    blocks: &SyncSender<Block>,
) {
    let peak = level::peak(data);
    shared.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
    if peak > 0.0 {
        shared.heard.store(true, Ordering::Relaxed);
    }
    if !shared.recording.load(Ordering::Relaxed) {
        block.1 = 0;
        return;
    }
    for frame in data.chunks_exact(channels.max(1)) {
        block.0[block.1] = frame.iter().sum::<f32>() / frame.len() as f32;
        block.1 += 1;
        if block.1 == BLOCK {
            // Full: the thread is behind, and this block is lost (the check runs on).
            let _ = blocks.try_send(*block);
            block.1 = 0;
        }
    }
}

fn set_status(shared: &Shared, status: Status) {
    *lock(&shared.status) = Some(status);
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // Nothing here holds an invariant a panic midway could break.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
