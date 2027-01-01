//! Windows' own menus follow its dark setting (issue #1059), as that of the icon by the clock.
//!
//! **This call isn't documented.** Microsoft documents a dark title bar, and nothing for
//! menus. `SetPreferredAppMode` is in `uxtheme.dll` without a name, only as number 135.
//! Chromium calls it (`base/win/dark_mode_support.cc`), and so does Microsoft's PowerToys
//! (`ZoomIt/Utility.cpp`).
//!
//! It counts for the whole app, so for all that Windows draws for it. It says that dark is
//! fine with us, not that we want it: which it is stays with Windows' setting.
//!
//! When the number is gone, or Windows is older than [`FIRST_BUILD`], nothing is called, and
//! menus are light as before. If the number ever gets another meaning, we can't tell: then
//! this file has to go, and nothing else with it.

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::core::{PCSTR, w};

/// Windows 10 version 1903. In the one before, number 135 is another function.
const FIRST_BUILD: u32 = 18362;
/// `SetPreferredAppMode` in `uxtheme.dll`.
const NUMBER: usize = 135;
/// `AllowDark`: as Windows is set. 0 is as if never called, 2 and 3 force dark and light.
const ALLOW_DARK: i32 = 1;

/// Takes how the app wants to look, and answers with how it was.
type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;

/// Let what Windows draws for this app be dark while Windows is. Once, before the first menu.
pub(super) fn allow() {
    if !allow_on(build(), find) {
        log::info!("this Windows has no dark menus for apps, so they stay light");
    }
}

/// Ask for it on the Windows with this `build` number, if it has the function: `find` looks
/// for that, and only where it's the one we mean. Whether it was asked for.
fn allow_on(build: Option<u32>, find: impl FnOnce() -> Option<SetPreferredAppMode>) -> bool {
    let known = build.is_some_and(|build| build >= FIRST_BUILD);
    let Some(set) = known.then(find).flatten() else {
        return false;
    };
    // SAFETY: it takes and gives a number, and from `FIRST_BUILD` on it's this function.
    unsafe { set(ALLOW_DARK) };
    true
}

/// The real build number, whatever Windows tells older programs; `None` if it doesn't say.
pub(crate) fn build() -> Option<u32> {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: a structure of ours that says its own size, only written during the call.
    let answer = unsafe { RtlGetVersion(&mut version) };
    answer.is_ok().then_some(version.dwBuildNumber)
}

fn find() -> Option<SetPreferredAppMode> {
    // SAFETY: a constant name, looked for in Windows' own folder only. It's never unloaded, so
    // the function stays.
    let library = unsafe { LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
    // SAFETY: a library that is loaded. A number below 65,536 in the name's place asks for the
    // function with that number, and isn't read as a name.
    let found = unsafe { GetProcAddress(library.ok()?, PCSTR(NUMBER as *const u8)) }?;
    // SAFETY: from one function pointer to another, with the shape that others found it has.
    Some(unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, SetPreferredAppMode>(found)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    thread_local! {
        static ASKED: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
    }

    /// In the place of Windows' own, which would change this whole test program.
    unsafe extern "system" fn fake(mode: i32) -> i32 {
        ASKED.with_borrow_mut(|asked| asked.push(mode));
        0
    }

    /// Whether `build` was asked for it, whether the function was looked for, and what that
    /// was given.
    fn on(build: Option<u32>, there: Option<SetPreferredAppMode>) -> (bool, bool, Vec<i32>) {
        let mut looked = false;
        let asked = allow_on(build, || {
            looked = true;
            there
        });
        (asked, looked, ASKED.take())
    }

    #[test]
    fn it_follows_windows_from_version_1903_and_forces_nothing() {
        for build in [18362, 19045, 26100] {
            assert_eq!(
                on(Some(build), Some(fake)),
                (true, true, vec![1]),
                "{build}"
            );
        }
    }

    /// There the same number is another function, which isn't even looked for.
    #[test]
    fn an_older_or_unknown_windows_is_never_called() {
        for build in [None, Some(0), Some(17763), Some(18361)] {
            assert_eq!(on(build, Some(fake)), (false, false, vec![]), "{build:?}");
        }
    }

    #[test]
    fn without_the_function_nothing_is_called() {
        assert_eq!(on(Some(26100), None), (false, true, vec![]));
    }

    /// Not 6.2 or the like, which Windows tells a program that doesn't say what it knows.
    #[test]
    fn windows_says_its_real_build() {
        assert!(build().expect("a number") > 10_000);
    }
}
