//! The person's own console window: how it was, its keys, its size, and writing to it.

use std::io;
use std::os::windows::io::AsRawHandle as _;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    DISABLE_NEWLINE_AUTO_RETURN, ENABLE_EXTENDED_FLAGS, ENABLE_INSERT_MODE,
    ENABLE_PROCESSED_OUTPUT, ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT, FlushConsoleInputBuffer,
    GetConsoleMode, GetConsoleScreenBufferInfo, GetConsoleTitleW, INPUT_RECORD, KEY_EVENT,
    KEY_EVENT_RECORD, LEFT_CTRL_PRESSED, RIGHT_CTRL_PRESSED, ReadConsoleInputW,
    SetConsoleCtrlHandler, SetConsoleMode, SetConsoleTitleW, WriteConsoleW,
};
use windows_sys::core::BOOL;

use super::worked;
use crate::grid::Size;
use crate::utf16::{FromUtf16, ToUtf16};

/// What the shell's console turned on in the person's: keys as Windows' own numbers, and
/// word of when the window is in front. It doesn't turn them off when it closes.
const TURN_OFF: &[u8] = b"\x1b[?9001l\x1b[?1004l";
/// The key Alt, whose release brings a character typed by its number.
const ALT: u16 = 0x12;
/// The most that is written at once; old consoles take no more than 64 KB.
const PIECE: usize = 16 << 10;

/// The standard handles, which no one closes while this runs.
fn keys() -> HANDLE {
    io::stdin().as_raw_handle()
}

fn screen() -> HANDLE {
    io::stdout().as_raw_handle()
}

fn mode(of: HANDLE) -> io::Result<CONSOLE_MODE> {
    let mut mode = 0;
    // SAFETY: the place for the answer outlives the call; another handle than a console's is
    // refused.
    worked(unsafe { GetConsoleMode(of, &mut mode) })?;
    Ok(mode)
}

fn set_mode(of: HANDLE, mode: CONSOLE_MODE) -> io::Result<()> {
    // SAFETY: it takes two numbers, and refuses another handle than a console's.
    worked(unsafe { SetConsoleMode(of, mode) })
}

/// How the person's console was.
pub struct Before {
    keys: CONSOLE_MODE,
    screen: CONSOLE_MODE,
    title: Vec<u16>,
}

impl Before {
    /// Remembers it, and has it read escape codes from now on, as this writes them.
    pub fn remember() -> io::Result<Before> {
        // Git Bash's own window looks like a terminal, but has no console.
        let (Ok(keys), Ok(shown)) = (mode(keys()), mode(screen())) else {
            return Err(io::Error::other(
                "this window has no Windows console. Use Windows Terminal or PowerShell",
            ));
        };
        let mut title = vec![0; 1_024];
        // SAFETY: the buffer is as long as is said, less the zero that ends it.
        let len = unsafe { GetConsoleTitleW(title.as_mut_ptr(), title.len() as u32 - 1) };
        title.truncate(len as usize);
        title.push(0);
        let codes = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        set_mode(screen(), shown | codes)?;
        Ok(Before {
            keys,
            screen: shown,
            title,
        })
    }

    pub fn put_back(&self) {
        let _ = print(TURN_OFF);
        let _ = set_mode(keys(), self.keys);
        let _ = set_mode(screen(), self.screen);
        // SAFETY: it ends in a zero and outlives the call.
        unsafe { SetConsoleTitleW(self.title.as_ptr()) };
    }
}

/// Every key goes to the shell as it is, also Ctrl+C, and the console says when its size
/// changes. Selecting with the mouse stays as the person has it.
pub fn take_keys_raw() -> io::Result<()> {
    let theirs = ENABLE_EXTENDED_FLAGS | ENABLE_QUICK_EDIT_MODE | ENABLE_INSERT_MODE;
    let kept = mode(keys())? & theirs;
    set_mode(
        keys(),
        kept | ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_WINDOW_INPUT,
    )?;
    set_mode(screen(), mode(screen())? | DISABLE_NEWLINE_AUTO_RETURN)
}

/// Drops the keys that nobody has read yet.
pub fn forget_keys() -> io::Result<()> {
    // SAFETY: it takes a handle, and refuses another than a console's.
    worked(unsafe { FlushConsoleInputBuffer(keys()) })
}

/// Ctrl+C and Ctrl+Break, which are for the shell and never for this program. That the
/// window closes is left to Windows: it ends both processes.
pub struct Signals;

impl Signals {
    pub fn catch() -> io::Result<Signals> {
        // SAFETY: the handler is there as long as the program, and touches nothing.
        worked(unsafe { SetConsoleCtrlHandler(Some(stays), 1) })?;
        Ok(Signals)
    }

    /// The inner process has the same console and hears them itself.
    pub fn pass_on_to(self, _inside: &Child) {}
}

/// Ctrl+C came while it wasn't a key.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "system" fn stays(signal: u32) -> BOOL {
    INTERRUPTED.fetch_or(signal == CTRL_C_EVENT, Ordering::SeqCst);
    matches!(signal, CTRL_C_EVENT | CTRL_BREAK_EVENT).into()
}

pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// This and the shell take Ctrl+C, also if this was started by something that turned it off:
/// that is handed down from one program to the next.
pub fn turn_ctrl_c_on() -> io::Result<()> {
    // SAFETY: no handler is given: that stands for this setting.
    worked(unsafe { SetConsoleCtrlHandler(None, 0) })
}

fn about() -> io::Result<CONSOLE_SCREEN_BUFFER_INFO> {
    let mut about = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: the place for the answer outlives the call.
    worked(unsafe { GetConsoleScreenBufferInfo(screen(), &mut about) })?;
    Ok(about)
}

pub fn size() -> io::Result<Size> {
    // The part that is seen: an old window has thousands of rows above it.
    let seen = about()?.srWindow;
    let count = |from: i16, to: i16| u16::try_from(i32::from(to) - i32::from(from) + 1);
    Ok(Size::nearest(
        count(seen.Left, seen.Right).unwrap_or(0),
        count(seen.Top, seen.Bottom).unwrap_or(0),
    ))
}

/// The escape code that puts the cursor of an empty screen where this window has its own.
pub fn to_cursor() -> io::Result<Vec<u8>> {
    let about = about()?;
    let (seen, at) = (about.srWindow, about.dwCursorPosition);
    // Counted from one. If it was scrolled out of sight, the nearest edge.
    let from = |edge: i16, at: i16| (i32::from(at) - i32::from(edge)).max(0) + 1;
    let (row, col) = (from(seen.Top, at.Y), from(seen.Left, at.X));
    Ok(format!("\x1b[{row};{col}H").into_bytes())
}

/// What the person types.
pub struct Keyboard {
    records: Vec<INPUT_RECORD>,
    units: Vec<u16>,
    text: FromUtf16,
    typed: Vec<u8>,
}

impl Keyboard {
    pub fn new() -> Keyboard {
        Keyboard {
            records: vec![INPUT_RECORD::default(); 512],
            units: Vec::new(),
            text: FromUtf16::default(),
            typed: Vec::new(),
        }
    }

    /// Waits for the next keys. There may be none, if something else happened to the window,
    /// such as another size.
    pub fn next(&mut self) -> io::Result<&[u8]> {
        let mut came = 0;
        // SAFETY: the buffer holds as many as is said, and both places outlive the call.
        worked(unsafe {
            ReadConsoleInputW(
                keys(),
                self.records.as_mut_ptr(),
                self.records.len() as u32,
                &mut came,
            )
        })?;
        self.units.clear();
        for record in &self.records[..came as usize] {
            if u32::from(record.EventType) != KEY_EVENT {
                continue;
            }
            // SAFETY: the type says that this is what is in there.
            let key = unsafe { &record.Event.KeyEvent };
            if let Some(unit) = character(key) {
                let times = usize::from(key.wRepeatCount.max(1));
                self.units.extend(std::iter::repeat_n(unit, times));
            }
        }
        self.typed.clear();
        self.text.add(&self.units, &mut self.typed);
        Ok(&self.typed)
    }
}

/// What a key brings, if anything. The console has made escape codes of the arrows and the
/// like, which come one character at a time.
fn character(key: &KEY_EVENT_RECORD) -> Option<u16> {
    // SAFETY: a number, whichever way it was written.
    let unit = unsafe { key.uChar.UnicodeChar };
    let down = key.bKeyDown != 0;
    match unit {
        // Ctrl+Space, or Ctrl+2 or Ctrl+@: a zero is what they bring. Otherwise it stands
        // for a key that brings nothing by itself, as Shift.
        0 => {
            let ctrl = key.dwControlKeyState & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
            let zero = match key.wVirtualKeyCode {
                0 => true,
                0x20 | 0x32 => ctrl,
                _ => false,
            };
            (down && zero).then_some(0)
        }
        _ if down => Some(unit),
        _ => (key.wVirtualKeyCode == ALT).then_some(unit),
    }
}

/// Writes to the person's console: escape codes, and text in UTF-8, in pieces as it comes.
#[derive(Default)]
pub struct Output(ToUtf16);

impl Output {
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let units = self.0.of(bytes);
        let mut rest = &units[..];
        while !rest.is_empty() {
            let mut piece = rest.len().min(PIECE);
            // Not between the halves of a character.
            if piece < rest.len() && matches!(rest[piece - 1], 0xd800..=0xdbff) {
                piece -= 1;
            }
            let mut wrote = 0;
            // SAFETY: that many units are there, and the place for the answer outlives the
            // call.
            worked(unsafe {
                WriteConsoleW(
                    screen(),
                    rest.as_ptr(),
                    piece as u32,
                    &mut wrote,
                    std::ptr::null(),
                )
            })?;
            if wrote == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            rest = &rest[(wrote as usize).min(piece)..];
        }
        Ok(())
    }
}

/// Writes to the person's console at once.
pub fn print(bytes: &[u8]) -> io::Result<()> {
    Output::default().write(bytes)
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Console::{KEY_EVENT_RECORD_0, SHIFT_PRESSED};

    use super::*;

    fn key(down: bool, code: u16, unit: u16, held: u32) -> KEY_EVENT_RECORD {
        KEY_EVENT_RECORD {
            bKeyDown: down.into(),
            wRepeatCount: 1,
            wVirtualKeyCode: code,
            wVirtualScanCode: 0,
            uChar: KEY_EVENT_RECORD_0 { UnicodeChar: unit },
            dwControlKeyState: held,
        }
    }

    #[test]
    fn a_key_brings_its_character_once() {
        assert_eq!(character(&key(true, 0x41, 0x61, 0)), Some(0x61));
        assert_eq!(character(&key(false, 0x41, 0x61, 0)), None);
        // Ctrl+C is a key like any other.
        assert_eq!(character(&key(true, 0x43, 3, LEFT_CTRL_PRESSED)), Some(3));
        // Alone, Shift and Ctrl bring nothing.
        assert_eq!(character(&key(true, 0x10, 0, SHIFT_PRESSED)), None);
        assert_eq!(character(&key(true, 0x11, 0, LEFT_CTRL_PRESSED)), None);
        // Ctrl+Space brings a zero, and Alt what was typed by number.
        assert_eq!(character(&key(true, 0x20, 0, LEFT_CTRL_PRESSED)), Some(0));
        assert_eq!(character(&key(false, ALT, 0xe9, 0)), Some(0xe9));
        assert_eq!(character(&key(false, ALT, 0, 0)), None);
    }
}
