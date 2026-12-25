//! For the trial: which windows of this program are on the screen, as the system has it.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSPoint, NSRect, NSString};

use crate::trial::line;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(which: u32, relative_to: u32) -> *mut c_void;
    fn CGGetActiveDisplayList(most: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> NSRect;
}

type Info = NSDictionary<NSString, AnyObject>;

/// Those on the screen now: each one's number, and what the script gets of it. No picture and
/// no title is asked for, so macOS asks no permission.
fn now() -> BTreeMap<i64, String> {
    const ON_SCREEN: u32 = 1;
    // Safety: the list is ours to release, which `Retained` does.
    let all: Option<Retained<NSArray<Info>>> =
        unsafe { Retained::from_raw(CGWindowListCopyWindowInfo(ON_SCREEN, 0).cast()) };
    let number = |of: &NSDictionary<NSString, AnyObject>, name: &str| {
        let value = of.objectForKey(&NSString::from_str(name));
        value.and_then(|value| Some(value.downcast_ref::<NSNumber>()?.as_f64()))
    };
    let mut found = BTreeMap::new();
    for window in all.iter().flat_map(|all| all.iter()) {
        if number(&window, "kCGWindowOwnerPID") != Some(f64::from(std::process::id())) {
            continue;
        }
        let id = number(&window, "kCGWindowNumber").unwrap_or(0.0) as i64;
        let alpha = number(&window, "kCGWindowAlpha").unwrap_or(0.0);
        // Safety: this one is a dictionary with texts for its keys.
        let bounds: Option<Retained<Info>> =
            unsafe { msg_send![&window, objectForKey: &*NSString::from_str("kCGWindowBounds")] };
        let [x, y, w, h] = ["X", "Y", "Width", "Height"]
            .map(|name| bounds.as_ref().and_then(|b| number(b, name)).unwrap_or(0.0));
        let seen = on_a_display(NSPoint::new(x + w / 2.0, y + 14.0));
        let text = format!(
            r#"{{"id":{id},"alpha":{alpha},"x":{x},"y":{y},"w":{w},"h":{h},"seen":{seen}}}"#
        );
        found.insert(id, text);
    }
    found
}

fn on_a_display(at: NSPoint) -> bool {
    let (mut displays, mut count) = ([0u32; 16], 0);
    // Safety: it writes no more than there's room for, and says how many.
    unsafe { CGGetActiveDisplayList(16, displays.as_mut_ptr(), &mut count) };
    displays[..count as usize].iter().any(|display| {
        // Safety: a plain question.
        let on = unsafe { CGDisplayBounds(*display) };
        let across = on.origin.x..on.origin.x + on.size.width;
        across.contains(&at.x) && (on.origin.y..on.origin.y + on.size.height).contains(&at.y)
    })
}

fn list(windows: &BTreeMap<i64, String>) -> String {
    let all: Vec<_> = windows.values().map(String::as_str).collect();
    format!("[{}]", all.join(","))
}

pub fn on_screen() -> String {
    list(&now())
}

thread_local! {
    /// The display the trial's windows stay on, by the system's number for it.
    static HOME: Cell<Option<u32>> = const { Cell::new(None) };
}

/// From here on the trial's windows stay on this display: somebody may work on another.
pub fn stay_on(display: u32) {
    HOME.set(Some(display));
}

/// The room for windows on the display the trial stays on, if it was given one.
pub fn home(mtm: MainThreadMarker) -> Option<NSRect> {
    let home = HOME.get()?;
    let number = |screen: &NSScreen| {
        // Safety: a plain getter; the dictionary has texts for its keys.
        let about: Retained<Info> = unsafe { msg_send![screen, deviceDescription] };
        let number = about.objectForKey(&NSString::from_str("NSScreenNumber"))?;
        Some(number.downcast_ref::<NSNumber>()?.as_u32())
    };
    let screens = NSScreen::screens(mtm);
    let found = screens.iter().find(|screen| number(screen) == Some(home));
    found.map(|screen| screen.visibleFrame())
}

/// How tall a window can be where new ones open, in points: the display without the menu bar
/// and the Dock. macOS cuts a taller one short. 0 if nobody can tell.
pub fn room() -> f64 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 0.0;
    };
    let main = || Some(NSScreen::mainScreen(mtm)?.visibleFrame());
    home(mtm).or_else(main).map_or(0.0, |room| room.size.height)
}

/// From here on no other one may show, not for a moment. One that does is said, and ends the
/// program at once: somebody may be sitting at this Mac. On a thread of its own, as an open
/// menu stops everything else.
pub fn watch() {
    let known = now();
    std::thread::spawn(move || {
        loop {
            if let Some((_, new)) = now().iter().find(|(id, _)| !known.contains_key(id)) {
                line(&format!("trial window-opened {new}"));
                std::process::exit(3);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}
