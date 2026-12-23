//! The inner process: passes keys and output through, and shares a copy.
//!
//! The person's terminal comes first. Keys have a thread of their own that does nothing
//! else. Output is written out before anything else is done with it, and what happens to
//! the copy can't hold it up for more than a moment ([`crate::queue`]). When sharing ends,
//! also by a mistake in here, the shell goes on.

use std::ffi::OsString;
use std::io::{self, Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, poll};
use rustix::termios::{OptionalActions, tcgetattr, tcgetwinsize, tcsetattr};
use signal_hook::consts::{SIGCHLD, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGWINCH};
use signal_hook::iterator::backend::SignalDelivery;
use signal_hook::iterator::exfiltrator::SignalOnly;
use yapp_terminal::local::{App, Tell, Why};

use crate::grid::Size;
use crate::guard::{AS_IT_SHOULD, TITLED};
use crate::queue::{End, Event, Queue};
use crate::shell::{Input, LocalKeys, Shell};
use crate::title::{self, Title};

/// How long the app gets to take the last words after the shell ended.
const LAST_WORDS: Duration = Duration::from_millis(300);
/// Output still read after the shell ended, in case something it left behind keeps writing.
const LEFTOVER: usize = 1 << 20;

/// Where in the source a panic was. Never its message, which can hold what was on screen.
static MISTAKE: Mutex<Option<String>> = Mutex::new(None);

/// Runs `command` or the person's shell until it ends.
pub fn run(command: &[OsString]) -> ExitCode {
    std::panic::set_hook(Box::new(remember_place));
    match pass_through(command) {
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
    let _ = crate::io::write(rustix::stdio::stderr(), &words);
    ExitCode::from(code)
}

/// Why it ends without the shell having ended.
enum Stop {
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

impl From<rustix::io::Errno> for Stop {
    fn from(e: rustix::io::Errno) -> Stop {
        Stop::System(e.into())
    }
}

fn pass_through(command: &[OsString]) -> Result<(u8, Option<String>), Stop> {
    let app = find_app()?;
    let terminal = rustix::stdio::stdin();
    let theirs = tcgetattr(terminal)?;
    let mut size = window()?;

    let (woken, wakes) = UnixStream::pair()?;
    let mut signals = SignalDelivery::with_pipe(
        woken,
        wakes,
        SignalOnly,
        [SIGCHLD, SIGWINCH, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP],
    )?;
    let program = command.first().map(|c| c.to_string_lossy().into_owned());
    let mut shell = Shell::start(command, &theirs, size).map_err(|e| {
        let program = program.unwrap_or_else(|| "your shell".to_owned());
        Stop::Say(format!("Couldn't start {program}: {e}"))
    })?;
    // No memory of this process in a crash dump, and no other program looking into it. Not
    // before the shell starts: it isn't meant for that.
    #[cfg(target_os = "linux")]
    let _ = rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);

    println!("YAPP asks whether to share this terminal. Nobody sees it before you say yes.");
    let mut raw = theirs.clone();
    raw.make_raw();
    tcsetattr(terminal, OptionalActions::Now, &raw)?;
    let input = shell.input()?;
    std::thread::spawn(move || keyboard(&input));
    let queue = Arc::new(Queue::default());
    let (sign, turned) = Sign::new()?;
    let shared = share(&queue, app, size, &sign)?;
    let mut shown = Window::new(queue.clone(), sign);

    let mut buf = vec![0; 65_536];
    let mut open = true;
    let code = loop {
        let [output, signalled, guarded, turns] =
            wait(&shell, signals.get_read(), &turned, open).map_err(|_| Stop::CutOff)?;
        if guarded {
            return Err(Stop::CutOff);
        }
        if turns {
            let _ = (&turned).read(&mut [0; 64]);
            shown.say_whether_shared()?;
        }
        if output {
            match crate::io::read(&shell.end, &mut buf) {
                Some(bytes) => shown.pass(bytes)?,
                // Nothing has the terminal open. The shell may still be there.
                None => open = false,
            }
        }
        if !signalled {
            continue;
        }
        for signal in signals.pending() {
            match signal {
                SIGCHLD | SIGTSTP => {}
                SIGWINCH => {
                    let now = window().map_err(|_| Stop::CutOff)?;
                    if now != size {
                        size = now;
                        shell.resize(size);
                        queue.push(Event::Resize(size));
                    }
                }
                _ => return Err(Stop::CutOff),
            }
        }
        if let Some(code) = shell.ended() {
            break code;
        }
    };
    // What it printed last may still be on its way.
    let mut left = LEFTOVER;
    while open && left > 0 && crate::io::readable(shell.end.as_fd(), Duration::ZERO) {
        let Some(bytes) = crate::io::read(&shell.end, &mut buf) else {
            break;
        };
        shown.pass(bytes)?;
        left = left.saturating_sub(bytes.len());
    }
    queue.finish();
    let _ = shared.recv_timeout(LAST_WORDS);
    shown.put_title_back()?;
    Ok((code, queue.ended().map(why)))
}

/// Whether viewers may see the terminal now, for its title. Told by the threads that share,
/// and shown by the one that writes to the terminal.
#[derive(Clone)]
struct Sign {
    shared: Arc<AtomicBool>,
    turns: Arc<UnixStream>,
}

impl Sign {
    /// It, and what can be read from once it turned.
    fn new() -> io::Result<(Sign, UnixStream)> {
        let (turns, turned) = UnixStream::pair()?;
        turns.set_nonblocking(true)?;
        turned.set_nonblocking(true)?;
        let sign = Sign {
            shared: Arc::default(),
            turns: Arc::new(turns),
        };
        Ok((sign, turned))
    }

    fn turn(&self, shared: bool) {
        self.shared.store(shared, Ordering::SeqCst);
        // Full only if it will be read anyway.
        let _ = (&*self.turns).write(&[0]);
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
struct Window {
    queue: Arc<Queue>,
    sign: Sign,
    /// None where a terminal has no title.
    title: Option<Title>,
    /// The outer process knows that the title was changed.
    titled: bool,
}

impl Window {
    fn new(queue: Arc<Queue>, sign: Sign) -> Window {
        Window {
            queue,
            sign,
            title: title::known().then(Title::default),
            titled: false,
        }
    }

    /// Output goes to the person first, then to the copy.
    fn pass(&mut self, bytes: &[u8]) -> Result<(), Stop> {
        self.write(bytes)?;
        if self.queue.ended().is_none() {
            self.queue.push(Event::Output(bytes.to_vec()));
        }
        if let Some(title) = &mut self.title {
            title.follow(bytes);
        }
        self.say_whether_shared()
    }

    fn say_whether_shared(&mut self) -> Result<(), Stop> {
        let Some(title) = &mut self.title else {
            return Ok(());
        };
        let shared = self.sign.shared.load(Ordering::SeqCst) && self.queue.ended().is_none();
        let say = title.say(shared);
        if !say.is_empty() && !std::mem::replace(&mut self.titled, true) {
            let _ = crate::io::write(rustix::stdio::stderr(), &[TITLED]);
        }
        self.write(say.as_bytes())
    }

    fn put_title_back(&mut self) -> Result<(), Stop> {
        let last = self.title.as_mut().map(Title::finish).unwrap_or_default();
        self.write(last.as_bytes())
    }

    fn write(&self, bytes: &[u8]) -> Result<(), Stop> {
        crate::io::write(rustix::stdio::stdout(), bytes).map_err(|_| Stop::CutOff)
    }
}

/// Waits for output, a signal, the end of the outer process, or the [`Sign`] to turn.
fn wait(
    shell: &Shell,
    signals: &UnixStream,
    turned: &UnixStream,
    open: bool,
) -> io::Result<[bool; 4]> {
    let stderr = rustix::stdio::stderr();
    let mut fds = [
        PollFd::new(signals, PollFlags::IN),
        // This end of the pipe has nothing to read; macOS says that the reader is gone only
        // when asked something.
        PollFd::new(&stderr, PollFlags::HUP | PollFlags::ERR),
        PollFd::new(turned, PollFlags::IN),
        PollFd::new(&shell.end, PollFlags::IN),
    ];
    let fds = if open { &mut fds[..] } else { &mut fds[..3] };
    match poll(fds, None) {
        Ok(_) | Err(rustix::io::Errno::INTR) => {}
        Err(e) => return Err(e.into()),
    }
    let is = |i: usize| fds.get(i).is_some_and(|f| !f.revents().is_empty());
    Ok([is(3), is(0), is(1), is(2)])
}

fn keyboard(input: &Input) {
    let mut buf = [0; 4_096];
    while let Some(keys) = crate::io::read(rustix::stdio::stdin(), &mut buf) {
        if input.type_in(LocalKeys(keys)).is_err() {
            return;
        }
    }
}

/// Shares on threads of its own. The receiver hears when that is over.
fn share(queue: &Arc<Queue>, app: App, size: Size, sign: &Sign) -> io::Result<mpsc::Receiver<()>> {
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
fn find_app() -> Result<App, Stop> {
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
    let opened_by = std::env::current_exe().ok();
    if let Some(dir) = opened_by.and_then(|me| yapp_terminal::opened::take_word(&me)) {
        return Some(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())?;
    let shared = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"))
    };
    Some(shared.join("yapp"))
}

fn window() -> io::Result<Size> {
    let size = tcgetwinsize(rustix::stdio::stdout())?;
    Ok(Size::nearest(size.ws_col, size.ws_row))
}

/// Words for a share that ended before the shell did.
fn why(end: End) -> String {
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
