//! The icon's window, with a taskbar that only remembers what it was told: nothing here
//! puts an icon by a real clock.

use std::cell::Cell;

use windows::Win32::UI::WindowsAndMessaging::{
    GMDI_USEDISABLED, GetMenuDefaultItem, GetMenuItemCount, GetMenuState, GetMenuStringW,
    GetWindowThreadProcessId, MF_BYPOSITION, MF_DISABLED, PM_REMOVE, PeekMessageW,
    PostThreadMessageW, SendMessageW, WM_ENDSESSION, WM_QUERYENDSESSION, WM_QUIT,
};

use super::*;
use crate::call_button::MicrophonePress;
use crate::staying::{InCall, Microphone};

thread_local! {
    static SAID: RefCell<Vec<(NOTIFY_ICON_MESSAGE, String)>> = const { RefCell::new(Vec::new()) };
    /// Whether the taskbar does what it's told.
    static WORKS: Cell<bool> = const { Cell::new(true) };
}

fn fake(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    assert_eq!(data.cbSize as usize, size_of::<NOTIFYICONDATAW>());
    let end = data.szTip.iter().position(|unit| *unit == 0);
    let tip = String::from_utf16_lossy(&data.szTip[..end.expect("a 0 at its end")]);
    // One that changes nothing only asks whether the icon is there.
    if message == NIM_ADD || (message == NIM_MODIFY && data.uFlags.0 != 0) {
        assert!(!data.hIcon.is_invalid(), "it has a picture");
    }
    SAID.with_borrow_mut(|said| said.push((message, tip)));
    WORKS.get()
}

struct Made {
    window: HWND,
    asked: Arc<Asked>,
    told: Rc<RefCell<Vec<Told>>>,
}

impl Made {
    fn new() -> Made {
        let (asked, told) = (Arc::<Asked>::default(), Rc::<RefCell<Vec<_>>>::default());
        let tell = told.clone();
        let tell = Box::new(move |t| tell.borrow_mut().push(t));
        let window = make_window(asked.clone(), tell, fake).expect("a window");
        asked.window.store(window.0 as isize, Ordering::SeqCst);
        Made {
            window,
            asked,
            told,
        }
    }

    fn send(&self, message: u32, w: usize, l: isize) -> isize {
        // SAFETY: a message to this thread's own window, with values only.
        unsafe { SendMessageW(self.window, message, Some(WPARAM(w)), Some(LPARAM(l))) }.0
    }

    /// Have it show `shows`; what the taskbar was told for that.
    fn shows(&self, shows: Option<Shows>) -> Vec<(NOTIFY_ICON_MESSAGE, String)> {
        *self.asked.shows.lock().unwrap() = shows;
        SAID.take();
        self.send(SHOW, 0, 0);
        SAID.take()
    }

    fn told(&self) -> Vec<Told> {
        self.told.take()
    }

    /// What's on its way to the window gets there.
    fn settle(&self) {
        let mut message = MSG::default();
        // SAFETY: this thread's own messages, handed to its own window.
        unsafe {
            while PeekMessageW(&mut message, Some(self.window), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        // SAFETY: this thread's own window.
        let _ = unsafe { DestroyWindow(self.window) };
        ICON.take();
    }
}

fn in_call(press: MicrophonePress) -> Shows {
    Shows {
        signed_out: false,
        news: false,
        call: Some(InCall {
            channel: yapp_domain::ChannelId::new(),
            microphone: Microphone::Open,
            press,
            screen: false,
            terminal: false,
            sound: false,
        }),
    }
}

fn messages(said: &[(NOTIFY_ICON_MESSAGE, String)]) -> Vec<NOTIFY_ICON_MESSAGE> {
    said.iter().map(|(message, _)| *message).collect()
}

#[test]
fn it_comes_changes_and_goes_as_the_app_says() {
    let made = Made::new();
    let added = [NIM_DELETE, NIM_ADD, NIM_SETVERSION];
    assert_eq!(messages(&made.shows(Some(Shows::default()))), added);
    assert_eq!(made.told(), [Told::There(true)]);
    let shows = in_call(MicrophonePress::Mute);
    assert_eq!(made.shows(Some(shows.clone())), [(NIM_MODIFY, shows.tip())]);
    assert!(made.told().is_empty(), "no news");
    assert_eq!(messages(&made.shows(None)), [NIM_DELETE]);
    assert_eq!(made.told(), [Told::There(false)]);
}

#[test]
fn a_new_taskbar_gets_the_icon_again_and_one_that_cant_is_asked_later() {
    let made = Made::new();
    made.shows(Some(Shows::default()));
    made.told();
    SAID.take();
    made.send(taskbar_started(), 0, 0);
    assert!(messages(&SAID.take()).contains(&NIM_ADD));
    assert_eq!(made.told(), [Told::There(false), Told::There(true)]);
    WORKS.set(false);
    made.send(taskbar_started(), 0, 0);
    assert_eq!(made.told(), [Told::There(false)], "closing quits meanwhile");
    WORKS.set(true);
    // What the timer brings.
    made.send(WM_TIMER, 1, 0);
    assert_eq!(made.told(), [Told::There(true)]);
}

#[test]
fn asked_whether_its_there_it_looks() {
    let made = Made::new();
    let look = || {
        let mut answer = made.asked.ask(LOOK);
        made.settle();
        answer.try_recv()
    };
    assert_eq!(look(), Ok(false), "nothing to show yet");
    made.shows(Some(Shows::default()));
    assert_eq!(look(), Ok(true));
    made.told();
    // Explorer ended, which nobody says.
    WORKS.set(false);
    assert_eq!(look(), Ok(false));
    assert_eq!(made.told(), [Told::There(false)]);
    WORKS.set(true);
    made.send(WM_TIMER, 1, 0);
    assert_eq!(look(), Ok(true), "back again");
}

#[test]
fn a_second_menu_waits_for_the_first() {
    let made = Made::new();
    made.shows(Some(Shows::default()));
    let asked = LPARAM((1 << 16 | WM_CONTEXTMENU) as isize);
    ICON.with_borrow_mut(|icon| {
        let icon = icon.as_mut().expect("the icon");
        let mut menu = || {
            matches!(
                icon.takes(FROM_ICON, WPARAM(0), asked),
                Some(Did::Menu { .. })
            )
        };
        assert!(menu());
        assert!(!menu());
    });
}

/// Whoever stops the icon's thread: the app hears it, and nobody waits for an answer.
#[test]
fn a_thread_that_ends_is_heard() {
    let (asked, (tell, told)) = (Arc::<Asked>::default(), std::sync::mpsc::channel());
    let ours = asked.clone();
    let thread = std::thread::spawn(move || {
        // It has nothing to show, so no real taskbar hears of it.
        listen(ours, Box::new(move |t| tell.send(t).expect("heard"))).expect("a window");
    });
    let window = std::iter::repeat_with(|| {
        std::thread::yield_now();
        window_of(asked.window.load(Ordering::SeqCst))
    });
    let window = window.flatten().next().expect("made");
    // SAFETY: plain calls with values only.
    unsafe {
        let its = GetWindowThreadProcessId(window, None);
        PostThreadMessageW(its, WM_QUIT, WPARAM(0), LPARAM(0)).expect("sent");
    }
    thread.join().expect("ended");
    assert!(told.recv().is_err(), "no more to come");
    assert!(asked.ask(LOOK).blocking_recv().is_err());
}

#[test]
fn a_press_opens_and_a_request_to_close_quits() {
    let made = Made::new();
    made.shows(Some(Shows::default()));
    made.told();
    for chosen in [NIN_SELECT, KEY_SELECT] {
        made.send(FROM_ICON, 0, (1 << 16 | chosen) as isize);
        assert_eq!(made.told(), [Told::Pressed(Press::Open)]);
    }
    made.send(WM_CLOSE, 0, 0);
    assert_eq!(made.told(), [Told::Pressed(Press::Quit)]);
    made.send(SHOW, 0, 0);
    assert!(made.told().is_empty(), "the window is still there");
}

/// Also while the icon is busy with the taskbar.
#[test]
fn it_never_holds_up_shutting_down() {
    let made = Made::new();
    let may_end = || made.send(WM_QUERYENDSESSION, 0, 0) != 0;
    assert!(may_end());
    ICON.with_borrow_mut(|_busy| assert!(may_end()));
    made.send(WM_ENDSESSION, 1, 0);
}

#[test]
fn what_comes_while_the_icon_is_busy_waits() {
    let made = Made::new();
    ICON.with_borrow_mut(|_busy| {
        made.send(WM_CLOSE, 0, 0);
        assert!(made.told().is_empty());
    });
    made.settle();
    assert_eq!(made.told(), [Told::Pressed(Press::Quit)]);
}

#[test]
fn the_menu_has_every_line_and_says_what_cant_be_chosen() {
    let shows = in_call(MicrophonePress::Nothing);
    let items = shows.menu();
    let menu = make_menu(&items).expect("a menu");
    // SAFETY: questions about a menu of ours, which goes at the end.
    unsafe {
        assert_eq!(GetMenuItemCount(Some(menu)) as usize, items.len());
        for (at, item) in items.iter().enumerate() {
            let mut words = [0; 200];
            let length = GetMenuStringW(menu, at as u32, Some(&mut words), MF_BYPOSITION);
            let words = String::from_utf16_lossy(&words[..length as usize]);
            let state = GetMenuState(menu, at as u32, MF_BYPOSITION);
            let grayed = state & (MF_GRAYED | MF_DISABLED).0 != 0;
            match item {
                Item::Gap => assert_ne!(state & MF_SEPARATOR.0, 0),
                Item::Says(says) => assert!(words == *says && grayed),
                Item::Does { label, works, .. } => {
                    assert!(words == *label && grayed != *works, "{label}")
                }
            }
        }
        let open = GetMenuDefaultItem(menu, 0, GMDI_USEDISABLED) as usize;
        assert_eq!(pressed(&items, open), Some(Press::Open));
        let _ = DestroyMenu(menu);
    }
    assert_eq!(pressed(&items, 0), None, "nothing chosen");
    assert_eq!(pressed(&items, 1), None, "only says something");
    assert_eq!(pressed(&items, items.len()), Some(Press::Quit));
}

#[test]
fn every_picture_is_an_icon_to_windows() {
    for size in [16, 20, 24, 32, 48, 64] {
        for (open, news) in [(false, false), (true, false), (false, true), (true, true)] {
            let icon = make_icon(Drawn { open, news }, size).expect("an icon");
            // SAFETY: made just now, and nobody else has it.
            unsafe { DestroyIcon(icon) }.expect("gone");
        }
    }
}
