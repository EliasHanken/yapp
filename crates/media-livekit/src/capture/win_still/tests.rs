//! The screen itself is only ever checked by hand: no test may read it. What a display
//! goes through is tried on a window of the test's own instead, in a test for a person to
//! run: `cargo test -p yapp-media-livekit --lib win_still -- --ignored`. It opens a small
//! red window, below the others and without the keyboard, for a moment.
#![allow(unsafe_code)] // Win32 calls; each block says why it is sound.

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, EnumDisplayMonitors, FillRect, GetDC, HDC, HMONITOR, ReleaseDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetClientRect, HWND_BOTTOM, MSG, PM_REMOVE, PeekMessageW,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow,
    WS_EX_NOACTIVATE, WS_POPUP,
};
use windows::core::{BOOL, HSTRING, w};

use super::*;

/// The displays, as GPUI has them.
fn displays() -> Vec<u64> {
    extern "system" fn note(display: HMONITOR, _: HDC, _: *mut RECT, all: LPARAM) -> BOOL {
        // SAFETY: the list below, which nothing else touches during the call.
        unsafe { &mut *(all.0 as *mut Vec<u64>) }.push(display.0 as u64);
        true.into()
    }
    let mut all: Vec<u64> = Vec::new();
    // SAFETY: `note` takes the parameter as the list it is, on this thread, before this
    // returns.
    unsafe { EnumDisplayMonitors(None, None, Some(note), LPARAM(&raw mut all as isize)) }.unwrap();
    all
}

/// The capturer's names for the sources of a kind; no picture is taken.
fn listed(kind: DesktopCaptureSourceType) -> Vec<(u64, String)> {
    let capturer = DesktopCapturer::new(DesktopCapturerOptions::new(kind)).unwrap();
    (capturer.get_source_list().into_iter())
        .map(|source| (source.id(), source.title()))
        .collect()
}

/// Asked for its number only. A test must never ask [`DesktopStills`] for a display, not
/// even one that shouldn't be there: a mistake would read the real screen.
#[test]
fn a_display_thats_gone_has_no_number_and_none_at_all_is_said() {
    assert_eq!(number_of(0), None);
    if let Some(stills) = DesktopStills::new() {
        assert!(stills.permitted(), "Windows asks nobody");
        assert_eq!(stills.stills(&[], &[]), Err(CaptureError::NotFound));
    }
}

#[test]
#[ignore = "wants a real display, which a computer without anyone at it may not have"]
fn each_display_is_one_of_the_capturers_screens() {
    let mut known: Vec<u64> = (listed(DesktopCaptureSourceType::Screen).into_iter())
        .map(|(id, _)| id)
        .collect();
    let mut there: Vec<u64> = (displays().into_iter())
        .map(|display| number_of(display).expect("it's there"))
        .collect();
    known.sort_unstable();
    there.sort_unstable();
    println!("the capturer's {known:?}, ours {there:?}");
    assert_eq!(known, there);
}

/// Set for the program that shows the window: this one again, as the capturer leaves out
/// windows of its own program.
const SHOW: &str = "YAPP_TEST_SHOWS_A_WINDOW";
const SIDE: i32 = 160;

fn title(process: u32) -> String {
    format!("YAPP's test of a picture ({process})")
}

/// A red window below all others, until the program is stopped.
fn show_a_window() {
    // SAFETY: a plain window of a class Windows has, made, painted and heard on this
    // thread only, with a brush of ours, until the program ends.
    unsafe {
        let window: HWND = CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("STATIC"),
            &HSTRING::from(title(std::process::id())),
            WS_POPUP,
            0,
            0,
            SIDE,
            SIDE,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, how).unwrap();
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        let red = CreateSolidBrush(COLORREF(0x00_0000FF));
        println!("\nshown");
        let mut message = MSG::default();
        loop {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            let (mut all, paint) = (RECT::default(), GetDC(Some(window)));
            GetClientRect(window, &mut all).unwrap();
            FillRect(paint, &all, red);
            ReleaseDC(Some(window), paint);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

struct Shown(Child);

impl Drop for Shown {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "opens a small window for a moment and takes a picture of that"]
fn a_picture_is_all_of_the_window_in_its_own_colours() {
    if std::env::var_os(SHOW).is_some() {
        return show_a_window();
    }
    let name = std::thread::current().name().unwrap().to_owned();
    let mut shown = Shown(
        Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture", &name])
            .env(SHOW, "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let said = BufReader::new(shown.0.stdout.take().unwrap());
    assert!(said.lines().any(|line| line.unwrap() == "shown"));
    let ours = title(shown.0.id());
    let by = Instant::now() + ANSWER_TIMEOUT;
    let window = loop {
        let windows = listed(DesktopCaptureSourceType::Window);
        match windows.into_iter().find(|(_, title)| *title == ours) {
            Some((id, _)) => break id,
            None => assert!(Instant::now() < by, "the window isn't listed"),
        }
    };
    let began = Instant::now();
    let still = picture(DesktopCaptureSourceType::Window, window).unwrap();
    println!("{still:?} after {:?}", began.elapsed());
    assert_eq!(still.width, still.height);
    assert_eq!(still.bgra.len(), (still.width * still.height * 4) as usize);
    let (pixels, _) = still.bgra.as_chunks::<4>();
    let red = (pixels.iter()).filter(|pixel| **pixel == [0, 0, 0xFF, 0xFF]);
    assert_eq!(red.count(), (still.width * still.height) as usize);
}
