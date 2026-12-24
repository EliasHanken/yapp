//! The inner process: passes keys and output through, and shares a copy.
//!
//! The person's terminal comes first. Keys have a thread of their own that does nothing
//! else. Output is written out before anything else is done with it, and what happens to
//! the copy can't hold it up for more than a moment ([`crate::queue`]). When sharing ends,
//! also by a mistake in here, the shell goes on.

use std::ffi::OsString;
use std::io::{self, Write as _};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use yapp_terminal::local::{App, Tell, Why};

use crate::grid::Size;
use crate::guard::{AS_IT_SHOULD, TITLED};
use crate::queue::{End, Event, Queue};
use crate::system::{self, Output, Waker};
use crate::title::{self, Title};

/// How long the app gets to take the last words after the shell ended.
pub const LAST_WORDS: Duration = Duration::from_millis(300);
/// Output still read after the shell ended, in case something it left behind keeps writing.
pub const LEFTOVER: usize = 1 << 20;

/// Where in the source a panic was. Never its message, which can hold what was on screen.
static MISTAKE: Mutex<Option<String>> = Mutex::new(None);

/// Runs `command` or the person's shell until it ends.
pub fn run(command: &[OsString]) -> ExitCode {
    std::panic::set_hook(Box::new(remember_place));
    match system::pass_through(command) {
        Ok((code, note)) => leave(code, note),
        Err(Stop::Say(words)) => leave(1, Some(words)),
        Err(Stop::System(e)) => leave(1, Some(format!("yapp-term couldn't start: {e}"))),
        // Without the last byte: a program was cut off, and the terminal needs a reset.
        Err(Stop::CutOff) => ExitCode::FAILURE,
    }
}

fn remember_place(about: &std::panic::PanicHookInfo<'_>) {
    let place = about
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()));
    *MISTAKE.lock().unwrap_or_else(PoisonError::into_inner) = place;
}

fn leave(code: u8, note: Option<String>) -> ExitCode {
    let mut words = note.unwrap_or_default().into_bytes();
    words.push(AS_IT_SHOULD);
    let _ = io::stderr().write_all(&words);
    ExitCode::from(code)
}

/// Why it ends without the shell having ended.
pub enum Stop {
    /// Before the shell started, with words for the person.
    Say(String),
    System(io::Error),
    /// The window closed, a signal came, or the outer process is gone.
    CutOff,
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Stop {
        Stop::System(e)
    }
}

/// Whether viewers may see the terminal now, for its title. Told by the threads that share,
/// and shown by the one that writes to the terminal.
#[derive(Clone)]
pub struct Sign {
    shared: Arc<AtomicBool>,
    turns: Waker,
}

impl Sign {
    /// Each turn of it wakes the thread that shows it by `turns`.
    pub fn new(turns: Waker) -> Sign {
        Sign {
            shared: Arc::default(),
            turns,
        }
    }

    /// The person said yes, and it still holds.
    pub fn is_shared(&self) -> bool {
        self.shared.load(Ordering::SeqCst)
    }

    fn turn(&self, shared: bool) {
        self.shared.store(shared, Ordering::SeqCst);
        self.turns.wake();
    }

    fn hears(&self, tell: Tell) {
        match tell {
            Tell::Share | Tell::Resume => self.turn(true),
            Tell::Stop | Tell::Pause => self.turn(false),
            _ => {}
        }
    }
}

/// The person's terminal window, which gets the output first.
pub struct Window {
    output: Output,
    queue: Arc<Queue>,
    sign: Sign,
    /// None where a terminal has no title.
    title: Option<Title>,
    /// The outer process knows that the title was changed.
    titled: bool,
}

impl Window {
    pub fn new(queue: Arc<Queue>, sign: Sign) -> Window {
        Window {
            output: Output::default(),
            queue,
            sign,
            title: title::known().then(Title::default),
            titled: false,
        }
    }

    /// Output goes to the person first, then to the copy.
    pub fn pass(&mut self, bytes: &[u8]) -> Result<(), Stop> {
        self.write(bytes)?;
        if self.queue.ended().is_none() {
            self.queue.push(Event::Output(bytes.to_vec()));
        }
        if let Some(title) = &mut self.title {
            title.follow(bytes);
        }
        self.say_whether_shared()
    }

    pub fn say_whether_shared(&mut self) -> Result<(), Stop> {
        let Some(title) = &mut self.title else {
            return Ok(());
        };
        let shared = self.sign.is_shared() && self.queue.ended().is_none();
        let say = title.say(shared);
        if !say.is_empty() && !std::mem::replace(&mut self.titled, true) {
            let _ = io::stderr().write_all(&[TITLED]);
        }
        self.write(say.as_bytes())
    }

    pub fn put_title_back(&mut self) -> Result<(), Stop> {
        let last = self.title.as_mut().map(Title::finish).unwrap_or_default();
        self.write(last.as_bytes())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), Stop> {
        self.output.write(bytes).map_err(|_| Stop::CutOff)
    }
}

/// Shares on threads of its own. The receiver hears when that is over.
pub fn share(
    queue: &Arc<Queue>,
    app: App,
    size: Size,
    sign: &Sign,
) -> io::Result<mpsc::Receiver<()>> {
    let (done, over) = mpsc::channel();
    let (listens, ends) = (app.handle()?, app.handle()?);
    let (told, turns) = (queue.clone(), sign.clone());
    std::thread::spawn(move || {
        while let Ok(Some(tell)) = listens.next() {
            told.push(Event::Tell(tell));
            turns.hears(tell);
        }
        told.close(End::AppGone);
        turns.turn(false);
    });
    let (queue, sign) = (queue.clone(), sign.clone());
    std::thread::spawn(move || {
        contain(&queue, || crate::share::run(&queue, app, size));
        ends.hang_up();
        sign.turn(false);
        let _ = done.send(());
    });
    Ok(over)
}

/// Runs the sharing; a panic in it ends the sharing and nothing else.
fn contain(queue: &Queue, sharing: impl FnOnce()) {
    if std::panic::catch_unwind(AssertUnwindSafe(sharing)).is_err() {
        queue.close(End::Broken);
    }
}

/// The app, if it will take this terminal.
pub fn find_app() -> Result<App, Stop> {
    let say = |words: &str| Err(Stop::Say(words.to_owned()));
    let Some(data) = data_dir() else {
        return say("Can't tell where YAPP keeps its data: set YAPP_DATA_DIR.");
    };
    match App::ask(&data) {
        Ok((app, Tell::Welcome)) => Ok(app),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            Err(Stop::Say(format!("Not sharing: {e}.")))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            say("YAPP isn't open. Open it, join a call, then try again.")
        }
        Ok((_, Tell::Refused { why })) => say(match why {
            Why::NoCall => "Join a call in YAPP first, then try again.",
            Why::AlreadySharing => "You're sharing another terminal already.",
            Why::NotAllowed => "You can't share a terminal in this call.",
            Why::TryingOut => "You're trying out a role in YAPP. Stop that first, then try again.",
            Why::Unknown => "YAPP can't share this terminal now.",
        }),
        _ => say("YAPP didn't answer. Try again, or restart it."),
    }
}

/// The app's data folder: of the app that opened this, else found the way the app finds it.
fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("YAPP_DATA_DIR") {
        return Some(dir.into());
    }
    system::data_dir()
}

/// Words for a share that ended before the shell did.
pub fn why(end: End) -> String {
    let because = match end {
        // No fault, but the window said nothing at the time.
        End::Declined => return "This terminal wasn't shared.".to_owned(),
        End::Stopped => return "This terminal wasn't shared any more.".to_owned(),
        End::AppGone => "YAPP closed or stopped answering".to_owned(),
        End::Behind => "the output came faster than it could be shared".to_owned(),
        End::Broken => {
            let place = MISTAKE.lock().unwrap_or_else(PoisonError::into_inner);
            let place = place.as_deref().unwrap_or("unknown place");
            format!("of a mistake in yapp-term ({place})")
        }
    };
    format!("Sharing ended before your shell did, because {because}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mistake_in_the_sharing_ends_only_the_sharing_and_repeats_nothing_from_the_screen() {
        let queue = Queue::default();
        std::panic::set_hook(Box::new(remember_place));
        contain(&queue, || panic!("a secret from the screen"));
        let _ = std::panic::take_hook();
        assert_eq!(queue.ended(), Some(End::Broken));
        let words = why(End::Broken);
        assert!(words.contains("inside.rs:"), "{words}");
        assert!(!words.contains("secret"), "{words}");
        // What the shell prints from here on is passed through and not kept.
        queue.push(Event::Output(b"more".to_vec()));
        assert_eq!(queue.next(None), crate::queue::Next::Closed);
    }
}
