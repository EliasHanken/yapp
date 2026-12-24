//! The inner process on macOS and Linux: one thread waits for output, signals and the rest.

use std::ffi::OsString;
use std::io::{self, Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, poll};
use rustix::termios::{OptionalActions, tcgetattr, tcgetwinsize, tcsetattr};
use signal_hook::consts::{SIGCHLD, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGWINCH};
use signal_hook::iterator::backend::SignalDelivery;
use signal_hook::iterator::exfiltrator::SignalOnly;

use super::shell::{Input, Shell};
use crate::grid::Size;
use crate::inside::{LAST_WORDS, LEFTOVER, Sign, Stop, Window, find_app, share, why};
use crate::queue::{Event, Queue};
use crate::shell::LocalKeys;

impl From<rustix::io::Errno> for Stop {
    fn from(e: rustix::io::Errno) -> Stop {
        Stop::System(e.into())
    }
}

/// Wakes the thread that writes to the terminal.
#[derive(Clone)]
pub struct Waker(Arc<UnixStream>);

impl Waker {
    /// It, and what can be read from once it was used.
    fn new() -> io::Result<(Waker, UnixStream)> {
        let (wakes, woken) = UnixStream::pair()?;
        wakes.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        Ok((Waker(Arc::new(wakes)), woken))
    }

    pub fn wake(&self) {
        // Full only if it will be read anyway.
        let _ = (&*self.0).write(&[0]);
    }
}

/// Runs `command` or the person's shell until it ends. Returns its code, and words for the
/// person if sharing ended before it.
pub fn pass_through(command: &[OsString]) -> Result<(u8, Option<String>), Stop> {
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
    let (turns, turned) = Waker::new()?;
    let sign = Sign::new(turns);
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
            match super::io::read(&shell.end, &mut buf) {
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
    while open && left > 0 && super::io::readable(shell.end.as_fd(), Duration::ZERO) {
        let Some(bytes) = super::io::read(&shell.end, &mut buf) else {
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
    while let Some(keys) = super::io::read(rustix::stdio::stdin(), &mut buf) {
        if input.type_in(LocalKeys(keys)).is_err() {
            return;
        }
    }
}

fn window() -> io::Result<Size> {
    let size = tcgetwinsize(rustix::stdio::stdout())?;
    Ok(Size::nearest(size.ws_col, size.ws_row))
}
