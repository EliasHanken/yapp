//! The icon by the clock on Windows' taskbar, and putting the window away. The icon belongs
//! to a window of our own that is never shown, on a thread of its own: its menu runs a loop
//! until something is chosen. That window is a top-level one, as only those are told that
//! the taskbar started again.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gpui::{App, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tokio::sync::oneshot;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS,
    NIM_SETVERSION, NIN_SELECT, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
    NOTIFYICONDATAW_0, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreateIconFromResourceEx, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetMessageW, GetSystemMetrics, HICON, HMENU, IsWindowVisible, KillTimer, LR_DEFAULTCOLOR,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MSGFLT_ALLOW, PostMessageW, RegisterClassW,
    RegisterWindowMessageW, SM_CXSMICON, SM_MENUDROPALIGNMENT, SW_HIDE, SW_SHOW, SW_SHOWNA,
    SetForegroundWindow, SetMenuDefaultItem, SetTimer, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, WINDOW_STYLE,
    WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DPICHANGED, WM_NULL, WM_TIMER, WNDCLASSW,
    WS_EX_TOOLWINDOW,
};
use windows::core::{HSTRING, w};

use super::picture::Drawn;
use super::{Item, Press, Shows, Taskbar, Told};

pub(crate) mod dark;

/// The taskbar tells of the icon with it.
const FROM_ICON: u32 = WM_APP;
/// The app has something new for the icon to show.
const SHOW: u32 = WM_APP + 1;
/// The app asks whether the icon is by the clock right now.
const LOOK: u32 = WM_APP + 2;
/// The app ends, and waits for the icon to go.
const GO: u32 = WM_APP + 3;
/// Chosen with Enter or Space, as [`NIN_SELECT`] is with the mouse (`NIN_KEYSELECT`, which
/// the crate lacks).
const KEY_SELECT: u32 = NIN_SELECT | 1;
/// The taskbar takes no icon while it's busy or not there: asked again so often.
const AGAIN_MS: u32 = 2000;
/// The version of the icon format, as Windows wants it named.
const ICON_FORMAT: u32 = 0x0003_0000;

type Tell = Box<dyn Fn(Told)>;
/// [`Shell_NotifyIconW`], or a fake in tests.
type Notify = fn(NOTIFY_ICON_MESSAGE, &NOTIFYICONDATAW) -> bool;

/// The window whose icon is by the clock, for taking it away from any thread; 0 for none.
static THERE: AtomicIsize = AtomicIsize::new(0);
/// The app ends: no icon any more.
static ENDED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The icon of this thread's window.
    static ICON: RefCell<Option<Icon>> = const { RefCell::new(None) };
}

/// The app's end: what to show, the window to wake for it, and who waits for an answer to
/// which message.
#[derive(Default)]
struct Asked {
    shows: Mutex<Option<Shows>>,
    window: AtomicIsize,
    waiting: Mutex<Vec<(u32, oneshot::Sender<bool>)>>,
}

impl Asked {
    /// Ask the icon's thread, so a taskbar that hangs holds up nobody else.
    fn ask(&self, message: u32) -> oneshot::Receiver<bool> {
        let (answer, answered) = oneshot::channel();
        self.waiting().push((message, answer));
        let window = window_of(self.window.load(Ordering::SeqCst));
        if !window.is_some_and(|window| post(window, message, WPARAM(0), LPARAM(0))) {
            // Nobody is there to answer.
            self.waiting().clear();
        }
        answered
    }

    fn answer(&self, message: u32, answer: bool) {
        for (_, waits) in self
            .waiting()
            .extract_if(.., |(asked, _)| *asked == message)
        {
            let _ = waits.send(answer);
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Vec<(u32, oneshot::Sender<bool>)>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Clock(Arc<Asked>);

/// The taskbar, which says to `tell` what becomes of the icon, on a thread of its own.
pub(super) fn start(tell: impl Fn(Told) + Send + 'static) -> Option<Rc<dyn Taskbar>> {
    dark::allow();
    let asked = Arc::new(Asked::default());
    let ours = asked.clone();
    let started = std::thread::Builder::new()
        .name(yapp_crash::last_step::ICON_THREAD.into())
        .spawn(move || {
            if let Err(e) = listen(ours, Box::new(tell)) {
                log::warn!("no icon by the clock, so closing the window quits: {e}");
            }
        });
    if let Err(e) = started {
        log::warn!("no icon by the clock, so closing the window quits: {e}");
        return None;
    }
    yapp_crash::last_step::set(take_away);
    Some(Rc::new(Clock(asked)))
}

impl Taskbar for Clock {
    fn show(&self, shows: Option<Shows>) {
        *self.0.shows.lock().unwrap_or_else(PoisonError::into_inner) = shows;
        // Not made yet: it looks once it is.
        if let Some(window) = window_of(self.0.window.load(Ordering::SeqCst)) {
            post(window, SHOW, WPARAM(0), LPARAM(0));
        }
    }

    fn is_there(&self) -> oneshot::Receiver<bool> {
        self.0.ask(LOOK)
    }

    fn end(&self) -> oneshot::Receiver<bool> {
        ENDED.store(true, Ordering::SeqCst);
        self.0.ask(GO)
    }

    fn hide_window(&self, window: &Window, cx: &mut App) {
        let Some(shown) = handle(window) else {
            return;
        };
        // GPUI hears of it at once, so not while it's in the middle of something.
        cx.spawn(async move |_| {
            // SAFETY: a plain call; a handle whose window is gone is refused.
            let _ = unsafe { ShowWindow(shown, SW_HIDE) };
        })
        .detach();
    }

    fn show_window(&self, window: &mut Window, in_front: bool, cx: &mut App) {
        let shown = handle(window);
        let window = Window::window_handle(window);
        cx.spawn(async move |cx| {
            // Asked here, as it may only be about to be hidden.
            // SAFETY: a plain question; a handle whose window is gone isn't visible.
            let hidden = shown.filter(|w| !unsafe { IsWindowVisible(*w) }.as_bool());
            if let Some(hidden) = hidden {
                let how = if in_front { SW_SHOW } else { SW_SHOWNA };
                // SAFETY: as in `hide_window`. It comes back as large as it was.
                let _ = unsafe { ShowWindow(hidden, how) };
            }
            if in_front {
                let _ = window.update(cx, |_, window, _| window.activate_window());
            }
        })
        .detach();
    }
}

/// The window as Windows knows it.
pub(crate) fn handle(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => window_of(handle.hwnd.get()),
        _ => None,
    }
}

fn window_of(handle: isize) -> Option<HWND> {
    (handle != 0).then_some(HWND(handle as *mut _))
}

/// Whether `message` is on its way to `window`.
fn post(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> bool {
    // SAFETY: a plain call with values only; a handle whose window is gone is refused.
    let posted = unsafe { PostMessageW(Some(window), message, w, l) };
    if let Err(e) = &posted {
        log::warn!("the icon by the clock wasn't told: {e}");
    }
    posted.is_ok()
}

fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    // SAFETY: `data` is whole, says its own size, and is only read.
    unsafe { Shell_NotifyIconW(message, data) }.as_bool()
}

/// Take the icon away for good as the app crashes, from any thread: it takes no lock.
fn take_away() {
    ENDED.store(true, Ordering::SeqCst);
    remove();
}

/// Take away the icon that's there.
fn remove() {
    if let Some(window) = window_of(THERE.swap(0, Ordering::SeqCst)) {
        notify(NIM_DELETE, &about(window));
    }
}

/// What names the icon of `window`.
fn about(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

/// Make the window, and hand on its messages until the app ends. If that stops before, the
/// icon goes too, and `tell` with it, which the app hears.
fn listen(asked: Arc<Asked>, tell: Tell) -> windows::core::Result<()> {
    let window = make_window(asked.clone(), tell, notify)?;
    asked.window.store(window.0 as isize, Ordering::SeqCst);
    post(window, SHOW, WPARAM(0), LPARAM(0));
    let mut message = MSG::default();
    // SAFETY: this thread's own messages, handed to its own window. 0 when asked to quit, -1
    // on an error: either way there's nothing more to hear.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        remove();
        let _ = DestroyWindow(window);
    }
    ICON.take();
    Ok(())
}

/// The window behind this thread's icon.
fn make_window(asked: Arc<Asked>, tell: Tell, notify: Notify) -> windows::core::Result<HWND> {
    let class = w!("YAPPClockIcon");
    // SAFETY: the class's strings are static and its procedure has the right shape; the window
    // belongs to this thread.
    let window = unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            lpszClassName: class,
            ..Default::default()
        });
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("YAPP"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )?
    };
    // SAFETY: a plain call for this thread's own window. Explorer may say it to a YAPP that
    // runs as administrator too.
    let _ = unsafe { ChangeWindowMessageFilterEx(window, taskbar_started(), MSGFLT_ALLOW, None) };
    ICON.set(Some(Icon {
        window,
        asked,
        tell,
        notify,
        shows: None,
        picture: None,
        there: false,
        choosing: false,
    }));
    Ok(window)
}

/// The window's messages.
extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let did = ICON.with(|icon| match icon.try_borrow_mut() {
        Ok(mut icon) => (icon.as_mut()).and_then(|icon| icon.takes(message, w, l)),
        // Telling the taskbar something lets messages in meanwhile: this one after that.
        Err(_) if is_for_icon(message) => {
            post(window, message, w, l);
            Some(Did::Taken)
        }
        // Answered now, whatever the icon is at: Windows may be asking to shut down.
        Err(_) => None,
    });
    match did {
        Some(Did::Taken) => {}
        // Not while the icon is borrowed: the menu hands on messages while it's open.
        Some(Did::Menu { shows, at }) => {
            let chosen = choose(window, &shows, at);
            ICON.with_borrow_mut(|icon| {
                if let Some(icon) = icon {
                    icon.choosing = false;
                    if let Some(press) = chosen {
                        (icon.tell)(Told::Pressed(press));
                    }
                }
            });
        }
        // SAFETY: the arguments are the ones Windows gave this window.
        None => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(0)
}

/// Whether [`Icon::takes`] does something with `message`.
fn is_for_icon(message: u32) -> bool {
    matches!(
        message,
        FROM_ICON | SHOW | LOOK | GO | WM_CLOSE | WM_TIMER | WM_DPICHANGED
    ) || message == taskbar_started()
}

/// The message that says that the taskbar is new, and has no icons.
fn taskbar_started() -> u32 {
    // SAFETY: a plain call; the same name has the same number for as long as Windows runs.
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// What came of a message.
enum Did {
    Taken,
    /// The menu is wanted, for what the icon shows.
    Menu {
        shows: Shows,
        at: (i32, i32),
    },
}

struct Icon {
    window: HWND,
    asked: Arc<Asked>,
    tell: Tell,
    notify: Notify,
    shows: Option<Shows>,
    /// What it looks like, how large, and as Windows has it.
    picture: Option<(Drawn, i32, HICON)>,
    /// It's by the clock.
    there: bool,
    /// Its menu is open.
    choosing: bool,
}

impl Icon {
    /// What the message does, if it's one for the icon.
    fn takes(&mut self, message: u32, w: WPARAM, l: LPARAM) -> Option<Did> {
        match message {
            FROM_ICON => {
                // The low half says what happened, and `w` where.
                match l.0 as u32 & 0xffff {
                    NIN_SELECT | KEY_SELECT => (self.tell)(Told::Pressed(Press::Open)),
                    WM_CONTEXTMENU if !self.choosing => {
                        let half = |from: usize| i32::from((w.0 >> from) as u16 as i16);
                        let at = (half(0), half(16));
                        let shows = self.shows.clone()?;
                        self.choosing = true;
                        return Some(Did::Menu { shows, at });
                    }
                    _ => {}
                }
            }
            SHOW => {
                let asked = self.asked.shows.lock();
                self.shows
                    .clone_from(&asked.unwrap_or_else(PoisonError::into_inner));
                self.refresh();
            }
            LOOK => {
                if self.there && !(self.notify)(NIM_MODIFY, &about(self.window)) {
                    self.is_there(false);
                    self.look_again(true);
                }
                self.asked.answer(LOOK, self.there);
            }
            GO => {
                self.refresh();
                self.asked.answer(GO, true);
            }
            // Someone from outside asks the app to close, like the installer or `taskkill`.
            // The window with the chat would only go away.
            WM_CLOSE => (self.tell)(Told::Pressed(Press::Quit)),
            WM_TIMER | WM_DPICHANGED => self.refresh(),
            _ if message == taskbar_started() => {
                self.is_there(false);
                self.refresh();
            }
            _ => return None,
        }
        Some(Did::Taken)
    }

    /// Have the taskbar show what's asked for; again a little later if it can't now.
    fn refresh(&mut self) {
        let wanted = !ENDED.load(Ordering::SeqCst);
        let Some(shows) = self.shows.clone().filter(|_| wanted) else {
            if self.there {
                (self.notify)(NIM_DELETE, &about(self.window));
                self.is_there(false);
            }
            return self.look_again(false);
        };
        let before = self.picture;
        let mut data = about(self.window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = FROM_ICON;
        data.hIcon = self.draw(&shows);
        put(&shows.tip(), &mut data.szTip);
        let shown = match self.there {
            true => (self.notify)(NIM_MODIFY, &data),
            false => self.add(&data),
        };
        // The taskbar keeps a copy, so the last one can go.
        if let Some((.., old)) = before.filter(|(.., old)| *old != data.hIcon) {
            // SAFETY: made by `draw`, and nobody has it any more.
            let _ = unsafe { DestroyIcon(old) };
        }
        self.is_there(shown);
        self.look_again(!shown);
    }

    fn add(&self, data: &NOTIFYICONDATAW) -> bool {
        // One the taskbar took without managing to say so would keep this one out.
        (self.notify)(NIM_DELETE, &about(self.window));
        let mut version = about(self.window);
        version.Anonymous = NOTIFYICONDATAW_0 {
            uVersion: NOTIFYICON_VERSION_4,
        };
        (self.notify)(NIM_ADD, data) && (self.notify)(NIM_SETVERSION, &version)
    }

    fn is_there(&mut self, there: bool) {
        if there {
            THERE.store(self.window.0 as isize, Ordering::SeqCst);
            // The app may have ended just before.
            if ENDED.load(Ordering::SeqCst) {
                return take_away();
            }
        }
        if std::mem::replace(&mut self.there, there) != there {
            (self.tell)(Told::There(there));
        }
    }

    fn look_again(&self, soon: bool) {
        // SAFETY: a timer of this thread's own window; without one, ending it does nothing.
        unsafe {
            match soon {
                true => {
                    SetTimer(Some(self.window), 1, AGAIN_MS, None);
                }
                false => {
                    let _ = KillTimer(Some(self.window), 1);
                }
            }
        }
    }

    /// The picture for `shows`, as large as the taskbar wants it: the last one if it's still
    /// that, and none if Windows can't make it.
    fn draw(&mut self, shows: &Shows) -> HICON {
        let drawn = Drawn {
            open: shows.microphone_is_open(),
            news: shows.news,
        };
        // SAFETY: plain questions about this thread's own window.
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(self.window)) };
        if let Some((.., picture)) = (self.picture).filter(|p| (p.0, p.1) == (drawn, size)) {
            return picture;
        }
        match make_icon(drawn, size) {
            Ok(picture) => {
                self.picture = Some((drawn, size, picture));
                picture
            }
            Err(e) => {
                log::warn!("couldn't draw the icon by the clock: {e}");
                self.picture
                    .map(|(.., picture)| picture)
                    .unwrap_or_default()
            }
        }
    }
}

fn make_icon(drawn: Drawn, size: i32) -> windows::core::Result<HICON> {
    let resource = drawn.resource(size.max(1) as usize);
    // SAFETY: the bytes are a whole icon (`resource`), and only read.
    unsafe { CreateIconFromResourceEx(&resource, true, ICON_FORMAT, size, size, LR_DEFAULTCOLOR) }
}

/// `text` into `place`, cut to fit, with a 0 after it.
fn put(text: &str, place: &mut [u16]) {
    let room = place.len() - 1;
    for (unit, to) in text.encode_utf16().take(room).zip(place) {
        *to = unit;
    }
}

/// Show the menu at `at` and wait for what is chosen in it, if anything is.
fn choose(window: HWND, shows: &Shows, at: (i32, i32)) -> Option<Press> {
    let items = shows.menu();
    let menu = match make_menu(&items) {
        Ok(menu) => menu,
        Err(e) => {
            log::warn!("no menu for the icon by the clock: {e}");
            return None;
        }
    };
    // SAFETY: the menu is ours until it's destroyed here, and the window is this thread's.
    // It has to be in front, or the menu wouldn't close with a click elsewhere, and be sent
    // something after, or the next menu would close at once (Microsoft's documentation of
    // `TrackPopupMenu`).
    let chosen = unsafe {
        let side = match GetSystemMetrics(SM_MENUDROPALIGNMENT) {
            0 => TPM_LEFTALIGN,
            _ => TPM_RIGHTALIGN,
        };
        let how = side | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY;
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenuEx(menu, how.0, at.0, at.1, window, None).0;
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        chosen
    };
    let press = usize::try_from(chosen)
        .ok()
        .and_then(|n| pressed(&items, n));
    if press.is_none() {
        // The keys go back to the icon.
        notify(NIM_SETFOCUS, &about(window));
    }
    press
}

/// What choosing the menu's command `n` asks for: they're counted from 1, 0 is none.
fn pressed(items: &[Item], n: usize) -> Option<Press> {
    match items.get(n.checked_sub(1)?)? {
        Item::Does { press, .. } => Some(*press),
        Item::Says(_) | Item::Gap => None,
    }
}

fn make_menu(items: &[Item]) -> windows::core::Result<HMENU> {
    // SAFETY: the menu is ours, and copies the words it's given.
    unsafe {
        let menu = CreatePopupMenu()?;
        for (n, item) in (1..).zip(items) {
            let (flags, words) = match item {
                Item::Gap => (MF_SEPARATOR, HSTRING::new()),
                Item::Says(words) => (MF_STRING | MF_GRAYED, HSTRING::from(words)),
                Item::Does { label, works, .. } => {
                    let grayed = if *works { MF_STRING } else { MF_GRAYED };
                    (MF_STRING | grayed, HSTRING::from(*label))
                }
            };
            if let Err(e) = AppendMenuW(menu, flags, n, &words) {
                let _ = DestroyMenu(menu);
                return Err(e);
            }
            // What a press on the icon does too.
            if pressed(items, n) == Some(Press::Open) {
                let _ = SetMenuDefaultItem(menu, n as u32, 0);
            }
        }
        Ok(menu)
    }
}

#[cfg(test)]
mod tests;
