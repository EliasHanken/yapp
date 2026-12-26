//! A bar of ours over the top of the page, in the game's own window: the question about a game
//! that doesn't answer, "The game is busy." with Wait and Close, and for a moment how to leave
//! the full screen. The page can't draw there or press it, and while the question has the keys
//! the page gets none.
//!
//! By keyboard as on the Mac: the arrows or Tab choose, Return presses what's chosen, Escape
//! waits, and leaves the full screen if there is one. The window's own keys go on: Ctrl+W closes
//! it, F11 fills the screen or not. Space does nothing, and a held key neither: whoever was playing a moment ago has a
//! thumb on it, and must not close the game by that.

use std::cell::Cell;
use std::rc::Rc;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, CreateFontW, DEFAULT_CHARSET,
    DeleteObject, FW_NORMAL, GetSysColor, GetSysColorBrush, HDC, HFONT, OUT_DEFAULT_PRECIS,
    SetBkColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::NotifyWinEvent;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{PCWSTR, w};

use super::TellWindow;
use crate::locks::Answer;
use crate::locks::keys::{self, Pressed};
use crate::window::Event;

/// Sizes at 100 %.
const HEIGHT: i32 = 44;
const EDGE: i32 = 16;
const BETWEEN: i32 = 8;
const BUTTON: (i32, i32) = (88, 28);
const LETTERS: i32 = 15;

/// How long the word about the full screen stays, in milliseconds.
const READ_IN: u32 = 4000;

/// What the bar is there for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Says {
    /// Wait for the page, or close it?
    Busy,
    /// How to leave the full screen. It goes by itself.
    FullScreen,
}

struct Inner {
    tell: TellWindow,
    /// The window fills the screen.
    fills: Rc<Cell<bool>>,
    words: HWND,
    /// Wait and Close, for a question.
    buttons: Option<[HWND; 2]>,
    /// The one Return presses while the bar has the keys.
    chosen: Cell<Answer>,
    font: Cell<HFONT>,
}

/// The bar, for as long as it's held.
pub struct Bar {
    window: HWND,
    pub says: Says,
}

impl Bar {
    /// Puts the bar over the top of the page in `frame`, the game's window.
    pub fn over(
        frame: HWND,
        says: Says,
        tell: TellWindow,
        fills: Rc<Cell<bool>>,
    ) -> windows_core::Result<Bar> {
        let class = WNDCLASSW {
            lpfnWndProc: Some(hears),
            lpszClassName: w!("YappGameBar"),
            // Safety: this program itself, and a brush of the system's, which nobody frees.
            hInstance: unsafe { GetModuleHandleW(None)? }.into(),
            hbrBackground: unsafe { GetSysColorBrush(COLOR_BTNFACE) },
            // Safety: one of the system's own pointers.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        let part = |inside: HWND, kind: PCWSTR, text: PCWSTR, style: WINDOW_STYLE, id: usize| {
            // Safety: classes that are there, text that never goes, and `inside` is a window of
            // this thread's.
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    kind,
                    text,
                    WS_CHILD | style,
                    0,
                    0,
                    0,
                    0,
                    Some(inside),
                    // A child's number stands where other windows have a menu.
                    Some(HMENU(id as *mut _)),
                    Some(class.hInstance),
                    None,
                )
            }
        };
        // Safety: the class lives as long as the program. The second time it's there already.
        unsafe { RegisterClassW(&class) };
        let (words, asks) = match says {
            Says::Busy => (w!("The game is busy."), true),
            Says::FullScreen => (w!("The game fills the screen. Esc goes back."), false),
        };
        let window = part(frame, class.lpszClassName, words, WS_CLIPSIBLINGS, 0)?;
        // From here on dropping it takes everything away again.
        let bar = Bar { window, says };
        let label = part(window, w!("STATIC"), words, WS_VISIBLE | SS_CENTERIMAGE_, 0)?;
        let button = |answer: Answer, text| {
            let style = WS_VISIBLE | WINDOW_STYLE(BS_PUSHBUTTON as u32);
            part(window, w!("BUTTON"), text, style, number(answer))
        };
        let buttons = match asks {
            true => Some([
                button(Answer::Wait, w!("Wait"))?,
                button(Answer::Close, w!("Close"))?,
            ]),
            false => None,
        };
        let inner = Box::new(Inner {
            tell,
            fills,
            words: label,
            buttons,
            chosen: Cell::new(Answer::Wait),
            font: Cell::new(HFONT::default()),
        });
        // Safety: the bar's own number is for this; `hears` takes the box back as it goes.
        unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(inner) as isize);
        }
        if let Some(inner) = inner_of(window) {
            inner.choose(Answer::Wait);
        }
        bar.place();
        // Safety: the bar's own window. The word tells whoever reads the screen by ear.
        unsafe {
            let _ = ShowWindow(window, SW_SHOWNA);
            NotifyWinEvent(EVENT_SYSTEM_ALERT, window, OBJID_WINDOW.0, 0);
            if says == Says::FullScreen {
                SetTimer(Some(window), 1, READ_IN, None);
            }
        }
        Ok(bar)
    }

    /// Over the whole width of its window, whatever size that has now, and above the page.
    pub fn place(&self) {
        let Some(inner) = inner_of(self.window) else {
            return;
        };
        let mut room = RECT::default();
        // Safety: this thread's own windows, and a font that's freed once nobody has it.
        unsafe {
            let Ok(frame) = GetParent(self.window) else {
                return;
            };
            let _ = GetClientRect(frame, &mut room);
            let scale = GetDpiForWindow(frame).max(96) as i32;
            let at = |points: i32| points * scale / 96;
            let font = CreateFontW(
                -at(LETTERS),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let height = at(HEIGHT);
            let top = (height - at(BUTTON.1)) / 2;
            let mut right = room.right - at(EDGE);
            let parts = inner.buttons.iter().flatten();
            for button in parts.clone() {
                right -= at(BUTTON.0);
                let _ = MoveWindow(*button, right, top, at(BUTTON.0), at(BUTTON.1), true);
                right -= at(BETWEEN);
            }
            let left = at(EDGE);
            let _ = MoveWindow(inner.words, left, 0, (right - left).max(0), height, true);
            for part in parts.chain([&inner.words]) {
                SendMessageW(
                    *part,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            let _ = DeleteObject(inner.font.replace(font).into());
            let _ = SetWindowPos(
                self.window,
                Some(HWND_TOP),
                0,
                0,
                room.right,
                height,
                SWP_NOACTIVATE,
            );
        }
    }

    /// Gives a question the keys, if its window has them. Whether it has them now.
    pub fn take_keys(&self) -> bool {
        // Safety: questions about windows, and the keys go to one of this thread's own.
        unsafe {
            let front = GetForegroundWindow();
            if self.says != Says::Busy || GetAncestor(self.window, GA_ROOT) != front {
                return false;
            }
            let _ = SetFocus(Some(self.window));
            GetFocus() == self.window
        }
    }

    /// Whether it lies over the page: nothing in the game's window or of its browser's covers its
    /// middle. Another program's window may, as over anything, and is only named.
    #[cfg(feature = "trial")]
    pub fn is_seen(&self) -> bool {
        let mut at = RECT::default();
        let mut kind = [0; 64];
        // Safety: questions about windows, with places of ours to write to.
        unsafe {
            let shown = IsWindowVisible(self.window).as_bool();
            let _ = GetWindowRect(self.window, &mut at);
            let middle = windows::Win32::Foundation::POINT {
                x: (at.left + at.right) / 2,
                y: (at.top + at.bottom) / 2,
            };
            let there = WindowFromPoint(middle);
            if there == self.window || GetParent(there).is_ok_and(|over| over == self.window) {
                return shown;
            }
            let length = GetClassNameW(there, &mut kind);
            let kind = String::from_utf16_lossy(&kind[..length as usize]);
            let inside = GetAncestor(there, GA_ROOT) == GetAncestor(self.window, GA_ROOT);
            // The browser's own windows, a menu or a question of the page's too.
            let browsers = kind.starts_with("Chrome_");
            crate::trial::line(&format!(
                "trial over-the-bar {kind:?} inside {inside}, the bar shown {shown}, {}x{}",
                at.right - at.left,
                at.bottom - at.top
            ));
            shown && !inside && !browsers
        }
    }

    /// Presses that button, as a click does.
    #[cfg(feature = "trial")]
    pub fn press(&self, answer: Answer) {
        let button = inner_of(self.window).and_then(|inner| inner.button(answer));
        if let Some(button) = button {
            // Safety: a button of this thread's own.
            unsafe { SendMessageW(button, BM_CLICK, None, None) };
        }
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        // Safety: this thread's own window; `hears` cleans up as it goes. One that went with
        // the game's window is only an error here.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

impl Inner {
    fn button(&self, answer: Answer) -> Option<HWND> {
        self.buttons.map(|[wait, close]| match answer {
            Answer::Wait => wait,
            Answer::Close => close,
        })
    }

    fn choose(&self, chosen: Answer) {
        self.chosen.set(chosen);
        for answer in [Answer::Wait, Answer::Close] {
            let style = match answer == chosen {
                true => BS_DEFPUSHBUTTON,
                false => BS_PUSHBUTTON,
            };
            if let Some(button) = self.button(answer) {
                // Safety: a button of this thread's own.
                unsafe {
                    SendMessageW(
                        button,
                        BM_SETSTYLE,
                        Some(WPARAM(style as usize)),
                        Some(LPARAM(1)),
                    )
                };
            }
        }
    }

    fn answer(&self, answer: Answer) {
        (self.tell)(match answer {
            Answer::Wait => Event::Wait,
            Answer::Close => Event::Leave,
        });
    }

    /// Every key ends here while the bar has them. The window's own keys do what they always do.
    fn key(&self, key: u16) {
        // Safety: a plain question about the keyboard.
        let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
        if let Some(event) = keys::of_the_window(key, control, self.fills.get()) {
            (self.tell)(event);
        }
        match keys::of_the_question(key) {
            Some(Pressed::Other) => self.choose(self.chosen.get().other()),
            Some(Pressed::Chosen) => self.answer(self.chosen.get()),
            Some(Pressed::Is(answer)) => self.answer(answer),
            None => {}
        }
    }
}

/// In the middle of its height. The crate has it as a number of another kind.
const SS_CENTERIMAGE_: WINDOW_STYLE = WINDOW_STYLE(0x200);

fn number(answer: Answer) -> usize {
    match answer {
        Answer::Wait => 1,
        Answer::Close => 2,
    }
}

fn inner_of<'a>(window: HWND) -> Option<&'a Inner> {
    // Safety: the number is none, or the box `over` put there, which goes with the window. This
    // is only used while the window is there, on its own thread.
    unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const Inner).as_ref() }
}

unsafe extern "system" fn hears(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let inner = inner_of(window);
    match (message, inner) {
        (WM_KEYDOWN, Some(inner)) => {
            // Bit 30: it was down already.
            if l.0 & (1 << 30) == 0 {
                inner.key(w.0 as u16);
            }
            LRESULT(0)
        }
        (WM_CHAR | WM_KEYUP, Some(_)) => LRESULT(0),
        (WM_COMMAND, Some(inner)) => {
            for answer in [Answer::Wait, Answer::Close] {
                if w.0 & 0xffff == number(answer) {
                    inner.answer(answer);
                }
            }
            LRESULT(0)
        }
        // The words have the bar's own colour behind them.
        (WM_CTLCOLORSTATIC, _) => unsafe {
            // Safety: the drawing that this message brings, and a brush of the system's.
            SetBkColor(HDC(w.0 as *mut _), COLORREF(GetSysColor(COLOR_BTNFACE)));
            LRESULT(GetSysColorBrush(COLOR_BTNFACE).0 as isize)
        },
        (WM_TIMER, _) => {
            // Safety: this window, on its own thread.
            let _ = unsafe { ShowWindow(window, SW_HIDE) };
            LRESULT(0)
        }
        (WM_NCDESTROY, Some(inner)) => {
            // Safety: the last message a window gets. Its box is taken out first, so nobody
            // finds it any more, and its font has no part left that uses it.
            unsafe {
                let _ = DeleteObject(inner.font.get().into());
                let kept = SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                drop(Box::from_raw(kept as *mut Inner));
                DefWindowProcW(window, message, w, l)
            }
        }
        // Safety: what Windows gave, handed on.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}
