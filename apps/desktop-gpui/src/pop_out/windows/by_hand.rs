//! The real windows, with made-up people in a made-up call: nothing is sent or heard, and no
//! server is needed. Neither runs with the other tests: they open windows on the screen.
//!
//! - `YAPP_TRY_POP_OUT=hand` opens YAPP to try popped-out tiles by hand, until it's closed.
//! - `YAPP_TRY_POP_OUT=check` does by itself what needs no real mouse, and closes again. The
//!   presses are messages to the tile alone; the pointer stays where it is.
//!
//! `cargo test -p yapp-gpui --lib pop_out::windows::by_hand -- --nocapture`

use std::rc::Rc;
use std::time::Duration;

use gpui::{AppContext as _, AsyncApp, Entity, WindowHandle, size};
use windows::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsWindowVisible, SendMessageW, WM_DPICHANGED, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP, WS_EX_TOPMOST, WindowFromPoint,
};

use super::tests::{BY_WINDOWS, DISPLAYS, monitor, windows_looks};
use super::*;
use crate::pop_out::shell_tests::{frame, made_up_call};
use crate::pop_out::{Target, ports};
use crate::shell::Shell;
use yapp_client_core::ClientEvent;

#[test]
fn popped_out_tiles_on_the_real_screen() {
    let Ok(how) = std::env::var("YAPP_TRY_POP_OUT") else {
        return;
    };
    let checks = match how.as_str() {
        "hand" => false,
        "check" => true,
        other => panic!("YAPP_TRY_POP_OUT is hand or check, not {other}"),
    };
    crate::logs::start("warn");
    let made = made_up_call(4);
    let (client, others) = (made.client.clone(), made.others.clone());
    let jobs = crate::job::Jobs::on(made.rt.handle());
    let done = Rc::new(std::cell::Cell::new(false));
    let ended = done.clone();
    let app = gpui_platform::application().with_assets(crate::icons::Assets);
    app.run(move |cx| {
        crate::keys::bind_keys(cx);
        ports::install(super::ports().expect("tiles left out of captures"), cx);
        cx.on_window_closed(|cx, _| {
            // The main one was closed, and its tiles went with it.
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let (display, bounds) = crate::lifecycle::placement(size(px(1200.0), px(800.0)), cx);
        let mut options = crate::lifecycle::window_options(display, bounds);
        options.focus = !checks;
        let opening = cx.open_window(options, move |window, cx| {
            crate::lifecycle::manage(window, cx);
            cx.new(|cx| Shell::new(jobs, client, false, None, Rc::default(), window, cx))
        });
        cx.spawn(async move |cx| {
            let main = opening.await.expect("a window");
            let shell = main.entity(cx).expect("the app");
            cx.background_executor().timer(Duration::from_secs(1)).await;
            for user in &others[..2] {
                shell.update(cx, |shell, cx| {
                    shell.pop_out(Target::Person(*user), cx);
                    shell.client.pretend_camera_frame(*user, frame((640, 360)));
                    let came = ClientEvent::CameraFrame { user_id: *user };
                    shell.on_event(Some(came), cx);
                });
            }
            if checks {
                check(&main, &shell, Target::Person(others[0]), cx).await;
                ended.set(true);
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    // As the app does at its end: here with both tiles open, after the checks.
    crate::quitting::close_what_is_left();
    assert!(!checks || done.get(), "it got to the end");
}

async fn settles(cx: &AsyncApp) {
    let while_it_draws = Duration::from_millis(500);
    cx.background_executor().timer(while_it_draws).await;
}

/// Where the shell put `target`'s tile, in pixels, and its window.
fn stands(shell: &Entity<Shell>, target: Target, cx: &mut AsyncApp) -> (RECT, HWND) {
    let (at, window) = shell.update(cx, |shell, _| {
        let out = shell.pop_outs.find(target).expect("popped out");
        let opened = out.opened.as_ref().expect("its window opened");
        (opened.at.expect("in its place"), opened.window)
    });
    let window = window.update(cx, |_, window, _| handle(window));
    let window = window.expect("open").expect("a real window");
    (pixels(&monitors(), at).expect("a display"), window)
}

/// The scale that GPUI draws `target`'s tile with.
fn drawn_at(shell: &Entity<Shell>, target: Target, cx: &mut AsyncApp) -> f32 {
    let window = shell.update(cx, |shell, _| {
        let out = shell.pop_outs.find(target).expect("popped out");
        out.opened.as_ref().expect("its window opened").window
    });
    let scale = window.update(cx, |_, window, _| window.scale_factor());
    scale.expect("open")
}

/// `message` to `window` alone, with the pointer said to be at `x`, `y` in it.
fn send(window: HWND, message: u32, held: usize, (x, y): (i32, i32)) {
    let at = LPARAM(((y as isize) << 16) | (x as isize & 0xffff));
    // SAFETY: to a window of this test's own, with values only, between GPUI's updates.
    unsafe { SendMessageW(window, message, Some(WPARAM(held)), Some(at)) };
}

async fn check(main: &WindowHandle<Shell>, shell: &Entity<Shell>, tile: Target, cx: &mut AsyncApp) {
    // SAFETY: a plain question.
    let in_front = || unsafe { GetForegroundWindow() };
    settles(cx).await;
    let before = in_front();
    let (place, window) = stands(shell, tile, cx);
    println!("the tile stands at {place:?}, before: {before:?}, tile: {window:?}");
    assert_eq!(area_of(window).unwrap(), place, "in its corner");
    // SAFETY: plain questions.
    let (visible, style) = unsafe {
        (
            IsWindowVisible(window),
            GetWindowLongPtrW(window, GWL_EXSTYLE),
        )
    };
    assert!(visible.as_bool());
    assert_ne!(style & WS_EX_TOPMOST.0 as isize, 0, "above other windows");
    assert_ne!(before, window, "opening took no keyboard");

    // A drag, to where the pointer happens to be, and let go there.
    let Some(pointer) = cursor() else {
        return println!("no pointer on this screen: the rest can't be checked");
    };
    send(window, WM_MOUSEMOVE, 0, (100, 60));
    send(window, WM_LBUTTONDOWN, 1, (100, 60));
    send(window, WM_MOUSEMOVE, 1, (110, 60));
    assert!(held(), "GPUI hears all of the mouse now");
    settles(cx).await;
    // SAFETY: a plain question.
    let scale = unsafe { GetDpiForWindow(window) } as f32 / USER_DEFAULT_SCREEN_DPI as f32;
    let now = area_of(window).unwrap();
    println!("dragged to {now:?}, the pointer is at {pointer:?}, scale {scale}");
    let slack = 4;
    assert!((now.left + (100.0 * scale) as i32 - pointer.x).abs() <= slack);
    assert!((now.top + (60.0 * scale) as i32 - pointer.y).abs() <= slack);
    send(window, WM_LBUTTONUP, 0, (100, 60));
    settles(cx).await;
    assert!(!held());
    let (corner, _) = stands(shell, tile, cx);
    println!("let go: {corner:?}");
    assert_eq!(area_of(window).unwrap(), corner, "in the corner nearest by");
    assert_eq!(in_front(), before, "a drag took no keyboard");

    // Pointed at, left, and pointed at again at the very same point. Windows' own word that
    // the pointer isn't there really waits until the tile was drawn.
    let bare = |cx: &mut AsyncApp| {
        shell.update(cx, |shell, cx| {
            let out = shell.pop_outs.find(tile).expect("popped out");
            let opened = out.opened.as_ref().expect("its window opened");
            opened.tile.read(cx).is_bare()
        })
    };
    // SAFETY: a plain call about this test's own window.
    let drawn =
        || unsafe { RedrawWindow(Some(window), None, None, RDW_INVALIDATE | RDW_UPDATENOW) };
    // SAFETY: a plain question.
    let is_over_it = unsafe { WindowFromPoint(pointer) } == window;
    for turn in ["first", "again", "once more"] {
        send(window, WM_MOUSEMOVE, 0, (90, 50));
        assert!(drawn().as_bool());
        let pointed_at = !bare(cx);
        send(window, WM_RBUTTONDOWN, 2, (90, 50));
        send(window, WM_RBUTTONUP, 0, (90, 50));
        assert!(!bare(cx), "its menu");
        settles(cx).await;
        let left = bare(cx);
        println!("{turn}: pointed at {pointed_at}, after it left bare {left}");
        assert!(is_over_it || (pointed_at && left), "{turn}");
    }

    // Its display is rescaled: Windows says so and suggests a size, which GPUI takes.
    // SAFETY: to a window of this test's own; what it points to outlives the call.
    let rescaled = |dpi: usize, suggested: RECT| unsafe {
        let suggested = LPARAM(&raw const suggested as isize);
        let dpi = WPARAM((dpi << 16) | dpi);
        SendMessageW(window, WM_DPICHANGED, Some(dpi), Some(suggested))
    };
    let larger = RECT {
        left: corner.left - 100,
        ..corner
    };
    let real = (scale * USER_DEFAULT_SCREEN_DPI as f32) as usize;
    rescaled(real * 3 / 2, larger);
    assert_ne!(area_of(window).unwrap(), corner);
    settles(cx).await;
    assert_eq!(area_of(window).unwrap(), corner, "back in its corner");
    rescaled(real, corner);
    settles(cx).await;

    // Carried over a border that isn't there, in the middle of this display, to one of a half
    // larger scale. Windows' word on which has most of the tile comes from this test.
    let all = monitors()[0].all;
    let border = (all.left + all.right) / 2;
    let half = |left: i32, right: i32| RECT { left, right, ..all };
    let halves = vec![
        monitor("left", half(all.left, border), scale),
        monitor("right", half(border, all.right), scale * 1.5),
    ];
    let wide = (corner.right - corner.left) as f32;
    for part in [0.94, 0.5, 0.06] {
        DISPLAYS.set(halves.clone());
        BY_WINDOWS.set(scale);
        let by = point(px(wide / scale * part), px(90.0));
        let mut swings = 0;
        for x in (border - 300..border + 500).chain((border - 300..border + 500).rev()) {
            let pointer = POINT { x, y: 500 };
            carry(window, by, pointer, &halves).unwrap();
            windows_looks(window);
            carry(window, by, pointer, &halves).unwrap();
            let rests = area_of(window).unwrap();
            windows_looks(window);
            carry(window, by, pointer, &halves).unwrap();
            swings += (area_of(window).unwrap() != rests) as u32;
            let larger = if x < border { 1.0 } else { 1.5 };
            assert_eq!(drawn_at(shell, tile, cx), scale * larger, "at {x}");
            let sized = (rests.right - rests.left) as f32 == (wide * larger).round();
            assert!(sized || swings > 0, "at {x}: {rests:?}");
        }
        println!("held at {part} of its width, it swings on {swings} of 1600 steps");
        assert_eq!(swings, 0);
        DISPLAYS.take();
        put(window, corner, SET_WINDOW_POS_FLAGS(0)).unwrap();
        settles(cx).await;
        assert_eq!(area_of(window).unwrap(), corner, "put back at its size");
    }

    // Let go right at that border, from either side: the pointer is on the half of the larger
    // scale, the tile's middle on the one that has the display's own.
    for (part, past, left, right) in [(0.94, 5, 1.0, 1.5), (0.06, -5, 1.5, 1.0)] {
        let halves = [
            monitor("left", half(all.left, border), scale * left),
            monitor("right", half(border, all.right), scale * right),
        ];
        let by = point(px(wide / scale * part), px(90.0));
        let pointer = POINT {
            x: border + past,
            y: 500,
        };
        carry(window, by, pointer, &halves).unwrap();
        let held = drawn_at(shell, tile, cx);
        put(window, corner, SET_WINDOW_POS_FLAGS(0)).unwrap();
        let (at_once, place) = (drawn_at(shell, tile, cx), area_of(window).unwrap());
        settles(cx).await;
        let later = drawn_at(shell, tile, cx);
        println!("held at {part}, drawn at {held}, let go: {at_once}, later {later}");
        assert_eq!((held, at_once, later), (scale * 1.5, scale, scale));
        assert_eq!(place, corner);
        assert_eq!(area_of(window).unwrap(), corner);
    }

    // "Go to its window", while YAPP is in front.
    let _ = main.update(cx, |_, window, _| window.activate_window());
    settles(cx).await;
    let is_in_front = main.update(cx, |_, window, _| handle(window));
    if is_in_front.ok().flatten() != Some(in_front()) {
        return println!("YAPP didn't get to the front here, so going to a tile isn't checked");
    }
    shell.update(cx, |shell, cx| shell.go_to_tile(tile, cx));
    settles(cx).await;
    assert_eq!(in_front(), window, "it has the keyboard now");
    assert_eq!(area_of(window).unwrap(), corner, "and stayed where it was");
    println!("all of it went well");
}
