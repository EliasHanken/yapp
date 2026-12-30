//! Windows' hot keys (`RegisterHotKey`): one combination at a time, without a hook that
//! would see every other key. A press comes as a message to the thread that took the keys,
//! so a thread of their own takes them: it hears a press at once, however busy the app is.
//!
//! Windows says that the keys went down, never that they came up. What needs that too
//! (a talk key, docs/plans/2026-12-26-side-talk-key-in-games.md) can ask from this thread,
//! once it was told of the press.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WIN32_ERROR, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN, MapVirtualKeyW, RegisterHotKey, ToUnicode, UnregisterHotKey, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY, WM_QUIT,
};

use crate::layout::Place;
use crate::{Combination, GlobalKeys, Layout, Modifiers, Pressed, RegisterError, Registered};

/// Every key that types a character, the number pad left out: digits, letters, and those
/// that type something else from keyboard to keyboard (Windows' virtual key codes).
const TYPES: [std::ops::RangeInclusive<Place>; 5] = [
    0x30..=0x39,
    0x41..=0x5A,
    0xBA..=0xC1,
    0xDB..=0xDF,
    0xE2..=0xE2,
];

/// The highest id a program may give a hot key.
const LAST_ID: i32 = 0xBFFF;

/// Windows' hot keys. Asked on the main thread, whose keyboard layout is the one in use.
#[derive(Debug, Default)]
pub(crate) struct HotKeys {
    /// From the first combination on. It stays when that's given back: keys given back
    /// and taken again on another thread could look like somebody else's.
    listener: RefCell<Option<Rc<Listener>>>,
}

impl HotKeys {
    fn listener(&self) -> Result<Rc<Listener>, RegisterError> {
        if let Some(listener) = &*self.listener.borrow() {
            return Ok(listener.clone());
        }
        let started = Rc::new(Listener::start(Windows)?);
        self.listener.replace(Some(started.clone()));
        Ok(started)
    }
}

impl GlobalKeys for HotKeys {
    fn register(
        &self,
        combination: &Combination,
        pressed: Pressed,
    ) -> Result<Registered, RegisterError> {
        let key = (self.layout().place_of(combination)).ok_or(RegisterError::NoSuchKey)?;
        let kept = take(
            &self.listener()?,
            flags(combination.modifiers),
            key,
            pressed,
        )?;
        Ok(Registered::new(kept))
    }

    fn layout(&self) -> Layout {
        Layout::from_keys(TYPES.into_iter().flatten(), types)
    }
}

/// What takes keys and gives them back: Windows, or a pretend one in tests, which must
/// never take a key from the person at the computer.
trait Takes: Send + 'static {
    fn take(&mut self, id: i32, held: HOT_KEY_MODIFIERS, key: Place) -> Result<(), RegisterError>;
    fn give_back(&mut self, id: i32);
}

/// The real one. A hot key belongs to the thread that took it.
struct Windows;

impl Takes for Windows {
    fn take(&mut self, id: i32, held: HOT_KEY_MODIFIERS, key: Place) -> Result<(), RegisterError> {
        // SAFETY: plain values. Without a window, the presses come to this thread, which
        // looks for them in `listen`.
        unsafe { RegisterHotKey(None, id, held, u32::from(key)) }.map_err(|e| refused(&e))
    }

    fn give_back(&mut self, id: i32) {
        // SAFETY: plain values; it's only an error if there's no such hot key.
        let _ = unsafe { UnregisterHotKey(None, id) };
    }
}

/// What the thread is asked for.
enum Ask {
    Take {
        held: HOT_KEY_MODIFIERS,
        key: Place,
        pressed: Pressed,
        answer: mpsc::Sender<Result<i32, RegisterError>>,
    },
    GiveBack(i32),
}

/// The thread with the hot keys. Dropped, it ends and gives back what it still has.
#[derive(Debug)]
struct Listener {
    asks: mpsc::Sender<Ask>,
    id: u32,
    /// As long as this is here, Windows gives `id` to no other thread.
    _thread: JoinHandle<()>,
}

impl Listener {
    fn start(system: impl Takes) -> Result<Listener, RegisterError> {
        let (asks, asked) = mpsc::channel();
        let (say, started) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("yapp-global-keys".into())
            .spawn(move || {
                let mut message = MSG::default();
                // SAFETY: room for one message, of this thread. Looking makes the thread
                // its queue: before that, what's posted to it is lost.
                let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
                // SAFETY: takes nothing.
                let _ = say.send(unsafe { GetCurrentThreadId() });
                listen(system, &asked);
            })
            .map_err(|e| RegisterError::Failed(e.to_string()))?;
        Ok(Listener {
            asks,
            id: started.recv().map_err(|_| ended())?,
            _thread: thread,
        })
    }

    fn ask(&self, ask: Ask) -> Result<(), RegisterError> {
        self.asks.send(ask).map_err(|_| ended())?;
        self.post(WM_APP, 0)
    }

    fn post(&self, message: u32, w: usize) -> Result<(), RegisterError> {
        // SAFETY: plain values, to our own thread: `_thread` keeps its id from another's.
        unsafe { PostThreadMessageW(self.id, message, WPARAM(w), LPARAM(0)) }
            .map_err(|e| refused(&e))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // Refused only if it ended before.
        let _ = self.post(WM_QUIT, 0);
    }
}

/// A combination taken; dropped, it's given back. That isn't waited for: it's done before
/// whatever is asked next, and Windows does it itself when the program ends.
struct Kept {
    listener: Rc<Listener>,
    id: i32,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = self.listener.ask(Ask::GiveBack(self.id));
    }
}

/// Have `listener` take a combination, and wait for the answer.
fn take(
    listener: &Rc<Listener>,
    held: HOT_KEY_MODIFIERS,
    key: Place,
    pressed: Pressed,
) -> Result<Kept, RegisterError> {
    let (answer, answered) = mpsc::channel();
    listener.ask(Ask::Take {
        held,
        key,
        pressed,
        answer,
    })?;
    let id = answered.recv().map_err(|_| ended())??;
    Ok(Kept {
        listener: listener.clone(),
        id,
    })
}

/// The thread's work: do what's asked and tell of presses, until it's told to quit.
fn listen(mut system: impl Takes, asked: &mpsc::Receiver<Ask>) {
    let mut taken: HashMap<i32, Pressed> = HashMap::new();
    let mut last = 0;
    let mut message = MSG::default();
    // SAFETY: room for one message, and this thread's own are asked for.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        match message.message {
            WM_HOTKEY => {
                let id = i32::try_from(message.wParam.0).ok();
                if let Some(pressed) = id.and_then(|id| taken.get(&id)) {
                    pressed();
                }
            }
            WM_APP => asked.try_iter().for_each(|ask| match ask {
                Ask::Take {
                    held,
                    key,
                    pressed,
                    answer,
                } => {
                    // Not one given back a moment ago: a press of it may still be waiting.
                    last = last % LAST_ID + 1;
                    match system.take(last, held, key) {
                        Ok(()) if answer.send(Ok(last)).is_ok() => {
                            taken.insert(last, pressed);
                        }
                        // Who asked didn't wait.
                        Ok(()) => system.give_back(last),
                        Err(e) => {
                            let _ = answer.send(Err(e));
                        }
                    }
                }
                Ask::GiveBack(id) => {
                    taken.remove(&id);
                    system.give_back(id);
                }
            }),
            _ => {}
        }
    }
    for id in taken.into_keys() {
        system.give_back(id);
    }
}

fn ended() -> RegisterError {
    RegisterError::Failed("the thread for it ended".into())
}

/// Why Windows said no.
fn refused(e: &windows::core::Error) -> RegisterError {
    if e.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
        return RegisterError::Taken;
    }
    // The number alone: Windows says the rest in the computer's language.
    RegisterError::Failed(match WIN32_ERROR::from_error(e) {
        Some(e) => format!("Windows error {}", e.0),
        None => format!("Windows error {:#010x}", e.code().0),
    })
}

/// What Windows calls the modifiers. Holding the keys down is one press.
fn flags(m: Modifiers) -> HOT_KEY_MODIFIERS {
    [
        (m.command, MOD_WIN),
        (m.shift, MOD_SHIFT),
        (m.alt, MOD_ALT),
        (m.control, MOD_CONTROL),
    ]
    .into_iter()
    .filter(|(held, _)| *held)
    .fold(MOD_NOREPEAT, |all, (_, flag)| all | flag)
}

/// What `key` types, alone or with Shift. Asked as GPUI asks (`keyboard.rs` in its Windows
/// code), so that what it reports as pressed is found here.
fn types(key: Place, shift: bool) -> Option<String> {
    let code = u32::from(key);
    if !shift {
        // SAFETY: plain values.
        let typed = unsafe { MapVirtualKeyW(code, MAPVK_VK_TO_CHAR) };
        // The high half says whether it's a dead key, such as ¨; 0 is no character.
        let typed = char::from_u32(typed & 0xFFFF).filter(|typed| *typed != '\0')?;
        return Some(typed.to_lowercase().to_string());
    }
    let mut held = [0; 256];
    held[usize::from(VK_SHIFT.0)] = 0x80;
    let mut out = [0; 8];
    // SAFETY: the keys held and room for the answer, for the length of the call. 4 leaves
    // the keyboard as it was: a dead key pressed a moment ago still waits for its letter.
    let length = unsafe {
        let place = MapVirtualKeyW(code, MAPVK_VK_TO_VSC);
        ToUnicode(code, place, Some(&held), &mut out, 1 | 4)
    };
    // Below zero for a dead key, which is there all the same.
    let length = usize::try_from(length.unsigned_abs()).ok()?;
    String::from_utf16(out.get(..length)?).ok()
}

#[cfg(test)]
mod tests;
