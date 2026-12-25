//! Decoding a video in a process of its own, where the system doesn't do that itself
//! (Windows; docs/plans/2026-12-24-videos-in-chat.md, "Safety"). YAPP starts itself again as
//! the decoder ([`serve`]), without a window, and talks to it over its two pipes
//! ([`link`]). One that crashes, hangs or says what makes no sense ends a video, not a call.
//!
//! It protects the call, not yet the computer: the process has the person's own rights
//! until slice 6. It's given the video itself rather than a file to open, so that it needs
//! none of them for that.

mod child;
mod cutting;
mod link;
pub(super) mod shape;
#[cfg(test)]
pub(super) mod tests;
#[cfg(windows)]
mod walls;

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub use child::{OpenFile, serve};
pub(super) use link::Changes;

use super::{Decoder, Frame, Refused, Sound, Wanted};

/// Is the decoder YAPP starts, on this program's own pipes, until YAPP is gone or done. The
/// system does the decoding, where [`crate::videos`] knows how to ask it. `version` is YAPP's.
pub fn decode(version: &str) -> io::Result<()> {
    #[cfg(windows)]
    let mut open = super::win::open;
    #[cfg(not(windows))]
    let mut open = |_: &[u8], _: Wanted| -> Result<Box<dyn Decoder>, Refused> {
        Err(Refused::Here("nothing here decodes it".into()))
    };
    serve(io::stdin(), io::stdout(), version, &mut open)
}

/// How long an answer may take. Less than whoever plays it waits for something to happen.
const ANSWERS_WITHIN: Duration = Duration::from_secs(4);

/// The decoder: a program that does nothing but [`serve`].
pub struct Program {
    pub start: Box<dyn Fn() -> io::Result<Command> + Send + Sync>,
    /// Which version of YAPP this is. After an update its file is another one, and only the
    /// same version is talked to.
    pub version: &'static str,
}

/// What Windows' own libraries go by. The rest of what surrounds YAPP, such as a token or a
/// folder's name, isn't the decoder's to know.
const NEEDED: [&str; 2] = ["SystemRoot", "windir"];

/// What runs the decoder, and ends it when dropped.
trait Runs: Send {}

struct Running {
    child: Child,
    /// It's ended with these, also if YAPP is killed or crashes.
    #[cfg(windows)]
    _walls: walls::Walls,
}

impl Runs for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        // Ended by itself already, or it ends now.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One thing to be asked and answered.
type Talk = Box<dyn FnOnce(&mut dyn Write, &mut dyn Read) + Send>;

/// A decoder that runs. A thread of its own writes to it and reads from it, so nobody here
/// waits for one that hangs: it's ended, and that thread with it.
struct Process {
    talk: Sender<Talk>,
    _runs: Box<dyn Runs>,
}

fn didnt_start(e: io::Error) -> Refused {
    tracing::warn!("no decoder for a video: {e}");
    Refused::Failed("its decoder didn't start")
}

impl Process {
    /// Starts it, and gives it the video at `file`.
    fn start(program: &Program, file: &Path) -> Result<Process, Refused> {
        let here = didnt_start;
        let mut command = (program.start)().map_err(here)?;
        let needed = (NEEDED.iter()).filter_map(|name| Some((name, std::env::var_os(name)?)));
        (command.env_clear().envs(needed))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        walls::without_a_window(&mut command);
        let mut child = command.spawn().map_err(here)?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        // It reads nothing before it's told to, and it's told nothing before they're up.
        #[cfg(windows)]
        let walls = walls::Walls::around(&child).map_err(|e| {
            let _ = child.kill();
            here(e)
        })?;
        let runs = Running {
            child,
            #[cfg(windows)]
            _walls: walls,
        };
        let (to, from) = pipes.ok_or_else(|| here(io::ErrorKind::BrokenPipe.into()))?;
        let process = Process::over(to, from, Box::new(runs)).map_err(here)?;
        process.greet(program.version, file)?;
        Ok(process)
    }

    fn over(
        mut to: impl Write + Send + 'static,
        mut from: impl Read + Send + 'static,
        runs: Box<dyn Runs>,
    ) -> io::Result<Process> {
        let (talk, asked) = mpsc::channel::<Talk>();
        std::thread::Builder::new()
            .name("yapp-video-decoder".into())
            .spawn(move || asked.iter().for_each(|talk| talk(&mut to, &mut from)))?;
        Ok(Process { talk, _runs: runs })
    }

    fn greet(&self, version: &'static str, file: &Path) -> Result<(), Refused> {
        let hello = self.ask(move |_, mut from| link::hello(&mut from, version));
        if !hello.map_err(didnt_start)? {
            return Err(Refused::Failed("YAPP was updated. Start it again"));
        }
        let give = || {
            let file = File::open(file)?;
            let length = file.metadata()?.len();
            self.ask(move |mut to, _| link::put_file(&mut to, file, length))
        };
        give().map_err(didnt_start)
    }

    /// Asks, and waits for the answer. After an error it's of no more use.
    fn ask<T: Send + 'static>(
        &self,
        talk: impl FnOnce(&mut dyn Write, &mut dyn Read) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let (answer, answered) = mpsc::channel();
        let talk: Talk = Box::new(move |to, from| {
            // Nobody may wait for it any more.
            let _ = answer.send(talk(to, from));
        });
        let gone = || io::Error::from(io::ErrorKind::BrokenPipe);
        self.talk.send(talk).map_err(|_| gone())?;
        match answered.recv_timeout(ANSWERS_WITHIN) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => Err(io::ErrorKind::TimedOut.into()),
            Err(RecvTimeoutError::Disconnected) => Err(gone()),
        }
    }
}

/// A video's decoder, kept from one place it's opened at to the next.
pub(super) struct Kept {
    program: Program,
    changes: Changes,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    process: Option<Process>,
    /// How often it was opened: only the last is still read.
    opened: u64,
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Kept")
    }
}

impl State {
    fn ask<T: Send + 'static>(
        &mut self,
        talk: impl FnOnce(&mut dyn Write, &mut dyn Read) -> io::Result<link::Got<T>> + Send + 'static,
    ) -> link::Got<T> {
        let Some(process) = &self.process else {
            return Err(Refused::Damaged("its decoder has ended".into()));
        };
        match process.ask(talk) {
            Ok(got) => got,
            Err(e) => {
                self.process = None;
                Err(match e.kind() {
                    // As a slow computer is, with nothing wrong with the video.
                    io::ErrorKind::TimedOut => Refused::Failed("its decoder took too long"),
                    _ => Refused::Damaged(format!("its decoder failed: {e}")),
                })
            }
        }
    }
}

impl Kept {
    /// `program` decodes it, which is to be shown with these `changes`.
    pub(super) fn new(program: Program, changes: Changes) -> Kept {
        Kept {
            program,
            changes,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Nothing here is left half done by a panic.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the video at `file`. Whoever read it before gets nothing more.
    pub(super) fn open(
        self: &Arc<Kept>,
        file: &Path,
        wanted: Wanted,
    ) -> Result<Box<dyn Decoder>, Refused> {
        let mut state = self.state();
        state.opened += 1;
        if state.process.is_none() {
            state.process = Some(Process::start(&self.program, file)?);
        }
        let changes = self.changes;
        let opened = state.ask(move |mut to, mut from| {
            link::put_open(&mut to, wanted, changes)?;
            link::opened(&mut from)
        });
        if let Err(refused) = opened {
            state.process = None;
            return Err(refused);
        }
        Ok(Box::new(Remote {
            kept: self.clone(),
            opened: state.opened,
            wanted,
            pictures_from: Duration::ZERO,
            sound_after: None,
        }))
    }
}

/// What the decoder has open.
struct Remote {
    kept: Arc<Kept>,
    opened: u64,
    wanted: Wanted,
    /// Time only goes on, or a decoder that says otherwise could keep YAPP busy for good.
    pictures_from: Duration,
    sound_after: Option<Duration>,
}

impl Remote {
    /// The decoder, if this is still what it has open.
    fn state(&self) -> Option<MutexGuard<'_, State>> {
        let state = self.kept.state();
        (state.opened == self.opened).then_some(state)
    }

    fn ask<T: Send + 'static>(
        &self,
        talk: impl FnOnce(&mut dyn Write, &mut dyn Read) -> io::Result<link::Got<T>> + Send + 'static,
    ) -> link::Got<T> {
        match self.state() {
            Some(mut state) => state.ask(talk),
            None => Err(Refused::Failed("it was opened elsewhere")),
        }
    }
}

fn back_in_time() -> Refused {
    Refused::Damaged("its decoder goes back in time".into())
}

impl Decoder for Remote {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        let wanted = self.wanted;
        let frame = self.ask(move |mut to, mut from| {
            link::ask_frame(&mut to)?;
            link::frame(&mut from, wanted)
        })?;
        if let Some(frame) = &frame {
            if frame.at < self.pictures_from {
                return Err(back_in_time());
            }
            self.pictures_from = frame.at;
        }
        Ok(frame)
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        let Some(rate) = self.wanted.rate else {
            return Ok(None);
        };
        let sound = self.ask(move |mut to, mut from| {
            link::ask_sound(&mut to)?;
            link::sound(&mut from, rate)
        })?;
        if let Some(sound) = &sound {
            if self.sound_after.is_some_and(|before| sound.at <= before) {
                return Err(back_in_time());
            }
            self.sound_after = Some(sound.at);
        }
        Ok(sound)
    }

    /// The process does: it only opens the video elsewhere.
    fn goes_on(&self) -> bool {
        true
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        // Opened anew before it's let go of, as for a jump, the decoder goes on.
        if let Some(mut state) = self.state() {
            state.process = None;
        }
    }
}
