//! All that the trial asks of Windows. It hears of one key (RegisterHotKey) and asks about
//! that key alone (GetAsyncKeyState): no hook, no raw input. Of what's in front it asks the
//! rights and the shape, never a title or a name.

use std::time::Duration;

use anyhow::{Result, bail};
use windows::Win32::Foundation::{CloseHandle, ERROR_HOTKEY_ALREADY_REGISTERED, HANDLE, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetThreadDesktop,
    GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    QUNS_NOT_PRESENT, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_HOTKEY, WM_HOTKEY,
};

use crate::hold::{Look, Rights};
use crate::key::{Key, Mix};

/// The key, taken from every program until this is dropped. Stays on its thread, which is
/// the one Windows tells.
pub struct Taken {
    key: Key,
    mixes: Vec<Mix>,
    /// Those that Windows refused, and why.
    pub refused: Vec<(Mix, String)>,
}

/// Windows told of a press.
pub struct Press {
    pub mix: Mix,
    /// How long the word waited for us, by Windows' clock, which moves in steps of up to
    /// 16 ms. When the finger went down isn't told.
    pub waited: Duration,
}

impl Taken {
    pub fn take(key: Key) -> Result<Taken> {
        let mut taken = Taken {
            key,
            mixes: Vec::new(),
            refused: Vec::new(),
        };
        for mix in key.mixes() {
            let flags = HOT_KEY_MODIFIERS(mix.bits()) | MOD_NOREPEAT;
            // SAFETY: plain values; without a window, this thread is told.
            let answer =
                unsafe { RegisterHotKey(None, mix.number(), flags, u32::from(key.code())) };
            match answer {
                Ok(()) => taken.mixes.push(mix),
                Err(e) if e.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() => {
                    let why = "another program has it".to_owned();
                    taken.refused.push((mix, why));
                }
                Err(e) => taken.refused.push((mix, e.to_string())),
            }
        }
        match taken.refused.first() {
            Some((Mix::ALONE, why)) => bail!("{key} can't be taken: {why}. Pick another."),
            _ => Ok(taken),
        }
    }

    /// The next press, waiting up to `wait` for it.
    pub fn next_press(&self, wait: Duration) -> Option<Press> {
        let wait = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX - 1);
        let mut message = MSG::default();
        // SAFETY: `message` is ours to write to, and only our own hot keys' messages are
        // taken from this thread's queue.
        let told = unsafe {
            MsgWaitForMultipleObjectsEx(None, wait, QS_HOTKEY, MWMO_INPUTAVAILABLE);
            PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool()
        };
        let mix = Mix::numbered(message.wParam.0).filter(|_| told)?;
        // SAFETY: takes nothing.
        let now = unsafe { GetTickCount() };
        let waited = Duration::from_millis(now.wrapping_sub(message.time).into());
        Some(Press { mix, waited })
    }

    /// Whether Windows says that the key is down now.
    pub fn is_down(&self) -> bool {
        // SAFETY: a plain value. The sign says "down now"; the lowest bit is of no use.
        unsafe { GetAsyncKeyState(self.key.code().into()) < 0 }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        for mix in &self.mixes {
            // SAFETY: registered by this thread, given back once.
            let _ = unsafe { UnregisterHotKey(None, mix.number()) };
        }
    }
}

/// Have windows measured in real pixels, whatever the display's scale.
pub fn see_real_pixels() {
    // SAFETY: called before any window is asked about. Refused, only the shape can be off.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Whether the trial itself runs as administrator, which would hide what it's to find out.
pub fn we_are_administrator() -> bool {
    const SECURITY_MANDATORY_HIGH_RID: u32 = 0x3000;
    // SAFETY: takes nothing.
    level(unsafe { GetCurrentProcessId() }).is_some_and(|ours| ours >= SECURITY_MANDATORY_HIGH_RID)
}

/// What's in front, as far as an answer about the key depends on it.
pub fn look() -> Look {
    Look {
        rights: rights_in_front(),
        our_desktop: our_desktop(),
        // SAFETY: takes nothing.
        away: unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_NOT_PRESENT),
    }
}

/// The shape of what's in front, in words.
pub fn shape() -> &'static str {
    // SAFETY: takes nothing.
    let exclusive = unsafe { SHQueryUserNotificationState() };
    if exclusive.is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN) {
        return "exclusive full screen";
    }
    match covers_its_screen() {
        Some(true) => "covers the whole screen",
        Some(false) => "a window",
        None => "nothing",
    }
}

fn covers_its_screen() -> Option<bool> {
    let mut window = RECT::default();
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: both are ours to write to, and a window that's gone by now is only an error.
    unsafe {
        let front = GetForegroundWindow();
        GetWindowRect(front, &mut window).ok()?;
        let on = MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(on, &mut monitor).ok().ok()?;
    }
    let screen = monitor.rcMonitor;
    Some(
        window.left <= screen.left
            && window.top <= screen.top
            && window.right >= screen.right
            && window.bottom >= screen.bottom,
    )
}

fn rights_in_front() -> Rights {
    let mut process = 0;
    // SAFETY: `process` is ours to write to; with no window in front it stays 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    rights_of(process)
}

fn rights_of(process: u32) -> Rights {
    // SAFETY: takes nothing.
    let ours = level(unsafe { GetCurrentProcessId() });
    match (level(process), ours) {
        (Some(theirs), Some(ours)) if theirs <= ours => Rights::NoMoreThanOurs,
        (Some(_), Some(_)) => Rights::More,
        _ => Rights::NotTold,
    }
}

/// A process's integrity level, by which Windows decides who may ask about whom. `None` if
/// it won't say.
fn level(process: u32) -> Option<u32> {
    // The label and its SID, aligned as the label needs.
    let mut label = [0_u64; 16];
    let mut length = 0;
    // SAFETY: the handles are ours and closed; Windows writes at most the size it's given,
    // and the SID it points to lies in the same buffer.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        opened.ok()?;
        let told = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(label.as_mut_ptr().cast()),
            size_of_val(&label) as u32,
            &mut length,
        );
        let _ = CloseHandle(token);
        told.ok()?;
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let parts = *GetSidSubAuthorityCount(sid);
        Some(*GetSidSubAuthority(sid, u32::from(parts).checked_sub(1)?))
    }
}

/// Whether the keyboard belongs to the desktop we're on: the password screen has its own.
fn our_desktop() -> bool {
    // SAFETY: the input desktop's handle is ours and closed; this thread's isn't.
    unsafe {
        let Ok(input) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return false;
        };
        let theirs = desktop_name(HANDLE(input.0));
        let _ = CloseDesktop(input);
        let ours = GetThreadDesktop(GetCurrentThreadId()).ok();
        theirs.is_some() && theirs == ours.and_then(|ours| desktop_name(HANDLE(ours.0)))
    }
}

/// Only to compare with another.
///
/// # Safety
/// `desktop` is an open desktop.
unsafe fn desktop_name(desktop: HANDLE) -> Option<[u16; 64]> {
    let mut name = [0; 64];
    // SAFETY: the caller's handle, and Windows writes at most the size it's given.
    let told = unsafe {
        GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        )
    };
    told.ok().map(|()| name)
}

#[cfg(test)]
mod tests {
    // None of these takes a key or asks about one.
    use super::*;

    #[test]
    fn we_have_no_more_rights_than_ourselves() {
        assert_eq!(rights_of(std::process::id()), Rights::NoMoreThanOurs);
    }

    #[test]
    fn windows_own_process_isnt_taken_for_an_ordinary_one() {
        const SYSTEM: u32 = 4;
        assert_ne!(rights_of(SYSTEM), Rights::NoMoreThanOurs);
        assert_eq!(rights_of(0), Rights::NotTold, "nothing in front");
    }
}
