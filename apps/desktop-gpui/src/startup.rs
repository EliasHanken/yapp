//! YAPP starting by itself when you sign in to Windows: off until you choose it, for you
//! alone, and with no administrator asked. Windows has a list of what starts, which is behind
//! [`StartList`], and a switch of its own for each program on it (Settings › Apps ›
//! Startup). What you turned off there stays off: YAPP says so, and never turns it on again.
//!
//! Started this way YAPP goes straight to its icon by the clock (`staying.rs`), if it can.
#![cfg_attr(not(any(windows, test)), allow(dead_code))] // Only Windows has it.

#[cfg(windows)]
mod windows;

use std::rc::Rc;

use gpui::{App, Global};

/// The argument Windows starts YAPP with.
const BY_ITSELF: &str = "--started-by-windows";

/// Whether YAPP starts when you sign in to the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Starts {
    No,
    Yes,
    /// It's on the list, but you turned it off in Windows' own settings.
    OffInWindows,
}

/// The system's list of what starts, or a fake in tests.
pub(crate) trait StartList {
    fn starts(&self) -> Starts;
    /// Put YAPP on the list or take it off, or say why not.
    fn choose(&self, on: bool) -> Result<(), String>;
}

struct Startup {
    list: Rc<dyn StartList>,
    /// As last looked up.
    starts: Starts,
}

impl Global for Startup {}

/// Offer it, where the system has such a list.
pub(crate) fn install(cx: &mut App) {
    #[cfg(windows)]
    if let Some(list) = crate::HAS_DEVICES.then(windows::list).flatten() {
        offer(Rc::new(list), cx);
    }
    #[cfg(not(windows))]
    let _ = cx;
}

pub(crate) fn offer(list: Rc<dyn StartList>, cx: &mut App) {
    let starts = list.starts();
    cx.set_global(Startup { list, starts });
}

/// Whether it starts by itself; `None` where that can't be chosen.
pub(crate) fn starts(cx: &App) -> Option<Starts> {
    cx.try_global::<Startup>().map(|s| s.starts)
}

/// Look again: it may have been changed in Windows meanwhile.
pub(crate) fn look(cx: &mut App) {
    if cx.has_global::<Startup>() {
        let startup = cx.global_mut::<Startup>();
        startup.starts = startup.list.starts();
    }
}

/// The choice in Settings changed.
pub(crate) fn choose(on: bool, cx: &mut App) -> Result<(), String> {
    let Some(list) = cx.try_global::<Startup>().map(|s| s.list.clone()) else {
        return Ok(());
    };
    let done = list.choose(on);
    look(cx);
    done
}

/// Whether Windows started YAPP, and not a person.
pub(crate) fn by_itself(mut args: impl Iterator<Item = String>) -> bool {
    args.any(|arg| arg == BY_ITSELF)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    use gpui::TestAppContext;

    use super::*;

    /// A list that only remembers, and can refuse.
    #[derive(Default)]
    pub(crate) struct FakeList {
        pub on: Cell<bool>,
        pub off_in_windows: Cell<bool>,
        pub refuses: Cell<bool>,
    }

    impl StartList for FakeList {
        fn starts(&self) -> Starts {
            match (self.on.get(), self.off_in_windows.get()) {
                (false, _) => Starts::No,
                (true, false) => Starts::Yes,
                (true, true) => Starts::OffInWindows,
            }
        }

        fn choose(&self, on: bool) -> Result<(), String> {
            if self.refuses.get() {
                return Err("no".into());
            }
            self.on.set(on);
            Ok(())
        }
    }

    pub(crate) fn pretend(cx: &mut App) -> Rc<FakeList> {
        let list = Rc::<FakeList>::default();
        offer(list.clone(), cx);
        list
    }

    #[gpui::test]
    fn it_is_off_until_chosen_and_windows_own_switch_wins(cx: &mut TestAppContext) {
        cx.update(|cx| {
            install(cx);
            assert_eq!(
                starts(cx),
                None,
                "a test never sees the computer's own list"
            );
            let list = pretend(cx);
            assert_eq!(starts(cx), Some(Starts::No));
            choose(true, cx).expect("chosen");
            assert_eq!(starts(cx), Some(Starts::Yes));
            list.off_in_windows.set(true);
            look(cx);
            assert_eq!(starts(cx), Some(Starts::OffInWindows));
            choose(true, cx).expect("still on the list");
            assert_eq!(
                starts(cx),
                Some(Starts::OffInWindows),
                "not turned on again"
            );
        });
    }

    #[test]
    fn only_windows_own_start_counts_as_by_itself() {
        let started = |args: &[&str]| by_itself(args.iter().map(|a| (*a).to_owned()));
        assert!(started(&["YAPP.exe", BY_ITSELF]));
        assert!(!started(&["YAPP.exe"]));
        assert!(!started(&["YAPP.exe", "yapp://invite/a/b"]));
    }
}
