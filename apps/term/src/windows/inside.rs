//! The inner process on Windows. Nothing here can wait for keys, output and processes at
//! once, so each has a thread that tells the one that writes to the person's console.
//!
//! The shell starts only once the person said yes. Its console draws all it has once more
//! whenever it likes, as when the window changes size, and so would show what came before.

use std::ffi::OsString;
use std::io::{self, PipeReader, Read as _};
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};
use windows_sys::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};

use super::command::programs;
use super::console::{self, Keyboard, Signals};
use super::parents;
use super::shell::{Input, Shell};
use crate::inside::{LAST_WORDS, LEFTOVER, Sign, Stop, Window, find_app, share, why};
use crate::queue::{End, Event, Queue};
use crate::shell::LocalKeys;

/// How long the console gets to print what is left after the shell ended.
const LAST_OUTPUT: Duration = Duration::from_secs(2);
/// Between two looks for Ctrl+C while YAPP asks.
const LOOKS: Duration = Duration::from_millis(100);

/// What the thread that writes to the person's console is told.
enum News {
    /// The shell printed this.
    Output(Vec<u8>),
    /// Something else is different; it looks for itself.
    Look,
    /// Nothing will be printed any more.
    Quiet,
}

/// Wakes the thread that writes to the terminal.
#[derive(Clone)]
pub struct Waker(SyncSender<News>);

impl Waker {
    pub fn wake(&self) {
        // Full only if there is news anyway, and it looks after each.
        let _ = self.0.try_send(News::Look);
    }
}

/// Which of the processes this waits for has ended.
#[derive(Clone, Default)]
struct Gone(Arc<AtomicU8>);

impl Gone {
    const SHELL: u8 = 1;
    /// The outer process, or this can't be told any more.
    const OUTER: u8 = 2;

    fn is(&self, which: u8) -> bool {
        self.0.load(Ordering::SeqCst) == which
    }
}

/// Runs `command` or the person's shell until it ends. Returns its code, and words for the
/// person if sharing ended before it.
pub fn pass_through(command: &[OsString]) -> Result<(u8, Option<String>), Stop> {
    let couldnt_start = |e: io::Error| {
        let program = command.first().map(|c| c.to_string_lossy().into_owned());
        let program = program.unwrap_or_else(|| "your shell".to_owned());
        Stop::Say(format!("Couldn't start {program}: {e}"))
    };
    let programs = programs(command).map_err(couldnt_start)?;
    let app = find_app()?;
    let mut size = console::size()?;
    let outer = parents::outer()?;
    // Ctrl+Break isn't a key even later.
    let _signals = Signals::catch()?;
    console::turn_ctrl_c_on()?;

    super::print(
        b"YAPP asks whether to share this terminal. Your shell starts once you say yes there.\r\n\
          Nobody sees anything before. Ctrl+C if you don't want to.\r\n",
    )?;
    let (tells, news) = sync_channel(4);
    let waker = Waker(tells.clone());
    let queue = Arc::new(Queue::default());
    let sign = Sign::new(waker.clone());
    let shared = share(&queue, app, size, &sign)?;
    wait_for_yes(&news, &sign, &queue, &outer)?;

    // Before the shell starts: its console first asks the person's where the cursor is, and
    // the answer comes as keys do.
    console::take_keys_raw()?;
    // What was typed so far was typed before there was a shell to type it to.
    console::forget_keys()?;
    // The shell begins below what the window shows already, and its console counts rows from
    // the top of the window. So the copy, which has nothing of that, begins there too.
    queue.push(Event::Output(console::to_cursor()?));
    let (shell, input, output) = Shell::start(&programs, size).map_err(couldnt_start)?;
    // No memory of this process in a crash report. Not before the shell starts: it would
    // inherit that, and it isn't meant for it.
    // SAFETY: it takes a number, and changes only this process.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    let gone = Gone::default();
    std::thread::spawn({
        let waker = waker.clone();
        move || keyboard(input, &waker)
    });
    std::thread::spawn(move || listen(output, &tells));
    std::thread::spawn({
        let (gone, process) = (gone.clone(), shell.process()?);
        move || watch(&[process, outer], &gone, &waker)
    });
    let mut shown = Window::new(queue.clone(), sign);

    let mut open = true;
    while !gone.is(Gone::SHELL) {
        match news.recv().map_err(|_| Stop::CutOff)? {
            News::Output(bytes) => shown.pass(&bytes)?,
            News::Look => shown.say_whether_shared()?,
            News::Quiet => open = false,
        }
        if gone.is(Gone::OUTER) {
            return Err(Stop::CutOff);
        }
        let now = console::size().map_err(|_| Stop::CutOff)?;
        if now != size {
            size = now;
            shell.console.resize(size);
            queue.push(Event::Resize(size));
        }
    }
    let code = shell.code();
    if open {
        finish(shell, &news, &mut shown)?;
    }
    queue.finish();
    let _ = shared.recv_timeout(LAST_WORDS);
    shown.put_title_back()?;
    Ok((code, queue.ended().map(why)))
}

/// Waits for the person's answer in YAPP. Anything but a yes ends this program.
fn wait_for_yes(
    news: &Receiver<News>,
    sign: &Sign,
    queue: &Queue,
    outer: &OwnedHandle,
) -> Result<(), Stop> {
    loop {
        let _ = news.recv_timeout(LOOKS);
        match queue.ended() {
            None => {}
            Some(End::AppGone) => {
                let words = "YAPP closed, so this terminal wasn't shared.";
                return Err(Stop::Say(words.to_owned()));
            }
            Some(end) => return Err(Stop::Say(why(end))),
        }
        if console::interrupted() {
            return Err(Stop::Say(why(End::Declined)));
        }
        if parents::has_ended(outer) {
            return Err(Stop::CutOff);
        }
        if sign.is_shared() {
            return Ok(());
        }
    }
}

/// Closes the shell's console, and shows what it printed last.
fn finish(shell: Shell, news: &Receiver<News>, shown: &mut Window) -> Result<(), Stop> {
    // Elsewhere, as it waits until that was read.
    std::thread::spawn(move || shell.console.close());
    let by = Instant::now() + LAST_OUTPUT;
    let mut left = LEFTOVER;
    while left > 0 {
        match news.recv_timeout(by.saturating_duration_since(Instant::now())) {
            Ok(News::Output(bytes)) => {
                shown.pass(&bytes)?;
                left = left.saturating_sub(bytes.len());
            }
            Ok(News::Look) => {}
            Ok(News::Quiet) | Err(_) => break,
        }
    }
    Ok(())
}

/// Passes on what the shell prints.
fn listen(mut output: PipeReader, tells: &SyncSender<News>) {
    let mut buf = vec![0; 65_536];
    while let Ok(n @ 1..) = output.read(&mut buf) {
        if tells.send(News::Output(buf[..n].to_vec())).is_err() {
            return;
        }
    }
    let _ = tells.send(News::Quiet);
}

/// Passes on what the person types. The window may have another size after anything it says.
fn keyboard(mut input: Input, waker: &Waker) {
    let mut keyboard = Keyboard::new();
    while let Ok(keys) = keyboard.next() {
        waker.wake();
        if input.type_in(LocalKeys(keys)).is_err() {
            return;
        }
    }
}

/// Waits until the shell or the outer process ends.
fn watch(shell_and_outer: &[OwnedHandle; 2], gone: &Gone, waker: &Waker) {
    let both = shell_and_outer.each_ref().map(|p| p.as_raw_handle());
    // SAFETY: two handles, which are open as long as they are borrowed here.
    let came = unsafe { WaitForMultipleObjects(2, both.as_ptr(), 0, INFINITE) };
    let which = if came == WAIT_OBJECT_0 {
        Gone::SHELL
    } else {
        Gone::OUTER
    };
    gone.0.store(which, Ordering::SeqCst);
    waker.wake();
}
