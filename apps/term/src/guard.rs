//! Puts the person's terminal back, whatever becomes of the sharing.
//!
//! While a terminal is shared it hands every key on as it is, which would leave it unusable
//! if this program just vanished. So the process the person starts only remembers how the
//! terminal was, starts [`crate::inside`] and waits. A crash or a `kill -9` there leaves
//! this one to put things right. If this one is killed instead, the shell it was started
//! from does that, as for any program, and `inside` ends by itself.

use std::ffi::OsString;
use std::io::{IsTerminal as _, Read as _};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP};

use crate::shell::MARK;

/// The first argument that makes this program the inner of the two.
pub const INSIDE: &str = "--inside";
/// The last byte `inside` leaves when it ended as it should.
pub const AS_IT_SHOULD: u8 = 0;
/// The byte it leaves once the window's title was changed ([`crate::title`]).
pub const TITLED: u8 = 1;

/// After a program was cut off: leave the full-screen mode it may have been in and turn off
/// what else it may have turned on (a drawing it hadn't finished, mouse, paste marks, focus
/// marks, other keypad keys, colours), and show the cursor. The cursor is saved first,
/// because leaving a full screen that wasn't entered would move it.
///
/// Keys too: kitty's keyboard protocol (`<u` takes back every change, `=0u` turns it off),
/// which has a state for each of the two screens, and xterm's modifyOtherKeys (`>4m`). A
/// terminal without them skips them, by the `<`, `=` and `>`. If one took them for the plain
/// `u` and `4m`, which are "back to the saved cursor" and "underline", the end of this puts
/// that right.
const RESET: &[u8] = b"\x1b7\x1b[?2026l\x1b[<99u\x1b[=0u\x1b[?1049l\x1b[<99u\x1b[=0u\x1b[>4m\
\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1004l\x1b[?2004l\x1b[?1l\x1b>\x1b[r\x1b8\
\x1b[0m\x1b[?25h\r\n";

/// How long `inside` gets to end after a signal.
const LEAVE: Duration = Duration::from_secs(2);

/// Shares this terminal while `command`, or the person's shell, runs in it.
pub fn run(command: &[OsString]) -> ExitCode {
    if std::env::var_os(MARK).is_some() {
        eprintln!(
            "This terminal is already shared, or was opened from one that is.\n\
             If it isn't: env -u {MARK} yapp-term"
        );
        return ExitCode::FAILURE;
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        eprintln!("Start yapp-term in a terminal window, by itself.");
        return ExitCode::FAILURE;
    }
    match guard(command) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("yapp-term couldn't start: {e}");
            ExitCode::FAILURE
        }
    }
}

fn guard(command: &[OsString]) -> std::io::Result<ExitCode> {
    let terminal = rustix::stdio::stdin();
    let before = tcgetattr(terminal)?;
    let mut signals =
        signal_hook::iterator::Signals::new([SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP])?;
    // Its errors come here and are shown once the terminal is back. The pipe is also how
    // it notices that this process is gone.
    let mut inside = Command::new(std::env::current_exe()?)
        .arg(INSIDE)
        .args(command)
        .stderr(Stdio::piped())
        .spawn()?;
    let pid = Pid::from_child(&inside);
    std::thread::spawn(move || {
        for signal in &mut signals {
            // Stopped, it would leave a terminal nobody can type in.
            if signal == SIGTSTP {
                continue;
            }
            if let Some(signal) = Signal::from_named_raw(signal) {
                let _ = kill_process(pid, signal);
            }
            std::thread::sleep(LEAVE);
            let _ = kill_process(pid, Signal::KILL);
        }
    });

    let mut words = Vec::new();
    if let Some(from) = inside.stderr.take() {
        let _ = from.take(4_096).read_to_end(&mut words);
    }
    let status = inside.wait()?;
    let as_it_should = words.last() == Some(&AS_IT_SHOULD);
    if !as_it_should {
        let _ = crate::io::write(rustix::stdio::stdout(), RESET);
        if words.contains(&TITLED) {
            let _ = crate::io::write(rustix::stdio::stdout(), crate::title::RESET);
        }
    }
    words.retain(|b| *b != TITLED);
    let _ = tcsetattr(terminal, OptionalActions::Now, &before);
    let words = String::from_utf8_lossy(&words);
    let words = words.trim_end_matches(char::from(AS_IT_SHOULD));
    if !words.is_empty() {
        eprintln!("{words}");
    } else if !as_it_should {
        eprintln!("yapp-term was stopped, and the shell in it with it.");
    }
    Ok(match status.code().map(u8::try_from) {
        Some(Ok(code)) => ExitCode::from(code),
        _ => ExitCode::FAILURE,
    })
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::{Config, Term, TermMode};
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;
    use crate::grid::Size;

    fn after(output: &[u8], kitty_keyboard: bool) -> (Term<VoidListener>, Processor) {
        let config = Config {
            kitty_keyboard,
            ..Config::default()
        };
        let mut term = Term::new(config, &Size { cols: 20, rows: 5 }, VoidListener);
        let mut parser = Processor::new();
        parser.advance(&mut term, output);
        (term, parser)
    }

    #[test]
    fn after_a_program_was_cut_off_keys_are_plain_again_on_both_screens() {
        // On each screen the program changed them, twice, and it was still drawing.
        let program = b"$ x\r\n\x1b[>1u\x1b[>15u\x1b[?1049h\x1b[>3u\x1b[=31u\x1b[4mfull\x1b[?2026h";
        let (mut term, mut parser) = after(program, true);
        assert!(term.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL));
        parser.advance(&mut term, RESET);
        assert!(!term.mode().contains(TermMode::ALT_SCREEN));
        assert!(!term.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL));
        parser.advance(&mut term, b"\x1b[?1049h");
        assert!(!term.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL));
    }

    #[test]
    fn a_terminal_without_those_keys_skips_them() {
        let (mut term, mut parser) = after(b"one\r\ntwo", false);
        parser.advance(&mut term, RESET);
        parser.advance(&mut term, b"three");
        let grid = term.grid();
        let line = |l: i32| -> String {
            let row = &grid[alacritty_terminal::index::Line(l)];
            row.into_iter().map(|cell| cell.c).collect()
        };
        assert_eq!(
            [line(0).trim(), line(1).trim(), line(2).trim()],
            ["one", "two", "three"]
        );
        assert!(
            grid[alacritty_terminal::index::Line(2)]
                .into_iter()
                .all(|cell| cell.flags.is_empty())
        );
    }
}
