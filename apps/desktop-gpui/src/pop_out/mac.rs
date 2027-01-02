//! A popped-out tile's window on macOS, where GPUI stops: GPUI's pop-up kind already is
//! a panel that doesn't activate the app, above other apps' windows and full screens and
//! on every desktop. This adds that a click doesn't give it the keyboard, that it shows
//! while YAPP is hidden, and moving it across displays.
//!
//! AppKit counts from the bottom left of the main display, upward; the rest of the app
//! from its top left, downward (`ports.rs`).

use std::rc::Rc;

use gpui::{Bounds, Pixels, Point, Window, point, px, size};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSPanel, NSScreen, NSWindowSharingType};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use super::ports::{Display, Floating, Ports};

/// The Mac's ports.
pub(crate) fn ports() -> Ports {
    Ports {
        float,
        displays,
        pointer,
        // By the window server: it comes along also while YAPP is busy, and takes part in
        // what macOS does with spaces and windows being dragged (`NSWindow.h`).
        drag: Some(Window::start_window_move),
        held,
        pointed_at: None,
        give_keyboard: Window::activate_window,
    }
}

/// See [`super::ports::Ports::float`].
pub(crate) fn float(window: &Window) -> Option<Floating> {
    let window = crate::quick_capture::mac::appkit_window(window)?;
    // GPUI opens its pop-ups as panels. One that takes the keyboard only if needed leaves
    // it where it is at a click or a drag: nothing in a tile needs typing.
    match window.clone().downcast::<NSPanel>() {
        Ok(panel) => panel.setBecomesKeyOnlyIfNeeded(true),
        Err(_) => {
            log::warn!("a popped-out tile's window is no panel: not opened");
            return None;
        }
    }
    // Hiding YAPP, or another app coming to the front, leaves it there.
    window.setCanHide(false);
    window.setHidesOnDeactivate(false);
    // Out of other programs' pictures of the screen, where macOS still honours this
    // (before 15). YAPP's own share leaves every window of the app out by itself
    // (`yapp_media_livekit::capture::mac`).
    window.setSharingType(NSWindowSharingType::None);
    let (placed, read) = (window.clone(), window);
    Some(Floating {
        place: Rc::new(move |bounds| {
            let Some(height) = main_height() else {
                return;
            };
            placed.setFrame_display(to_appkit(bounds, height), true);
            // Without making YAPP the app in front, or this the window with the keyboard.
            placed.orderFrontRegardless();
        }),
        // Never asked: the window server drags it (`ports`).
        carry: Rc::new(|_| {}),
        at: Rc::new(move || Some(from_appkit(read.frame(), main_height()?))),
    })
}

/// See [`super::ports::Ports::displays`].
pub(crate) fn displays() -> Vec<Display> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = NSScreen::screens(mtm);
    // The main display is the first, and the desktop is counted from it.
    let Some(height) = screens.firstObject().map(|main| main.frame().size.height) else {
        return Vec::new();
    };
    screens
        .iter()
        .map(|screen| Display {
            name: screen.localizedName().to_string(),
            all: from_appkit(screen.frame(), height),
            room: from_appkit(screen.visibleFrame(), height),
        })
        .collect()
}

/// See [`super::ports::Ports::pointer`].
pub(crate) fn pointer() -> Option<Point<Pixels>> {
    let at = NSEvent::mouseLocation();
    Some(point(px(at.x as f32), px((main_height()? - at.y) as f32)))
}

/// See [`super::ports::Ports::held`].
pub(crate) fn held() -> bool {
    NSEvent::pressedMouseButtons() & 1 != 0
}

/// How high the main display is, which turns AppKit's count into ours.
fn main_height() -> Option<f64> {
    let screens = NSScreen::screens(MainThreadMarker::new()?);
    Some(screens.firstObject()?.frame().size.height)
}

fn from_appkit(rect: NSRect, main_height: f64) -> Bounds<Pixels> {
    let top = main_height - (rect.origin.y + rect.size.height);
    Bounds::new(
        point(px(rect.origin.x as f32), px(top as f32)),
        size(px(rect.size.width as f32), px(rect.size.height as f32)),
    )
}

fn to_appkit(bounds: Bounds<Pixels>, main_height: f64) -> NSRect {
    let (width, height) = (
        f64::from(f32::from(bounds.size.width)),
        f64::from(f32::from(bounds.size.height)),
    );
    let bottom = main_height - f64::from(f32::from(bounds.bottom()));
    NSRect::new(
        NSPoint::new(f64::from(f32::from(bounds.left())), bottom),
        NSSize::new(width, height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_moves_a_tile_and_says_when_the_pointer_leaves_it() {
        let ports = ports();
        assert!(ports.drag.is_some(), "not YAPP, step by step");
        assert!(ports.pointed_at.is_none(), "GPUI sends an event here");
    }

    #[test]
    fn a_place_counted_from_the_top_goes_to_appkit_and_back() {
        // A display 1117 high, and a second one above and to the left of it.
        let main = 1117.0;
        let tile = Bounds::new(point(px(-800.0), px(-300.0)), size(px(320.0), px(180.0)));
        let there = to_appkit(tile, main);
        assert_eq!(
            (there.origin.x, there.origin.y),
            (-800.0, 1117.0 + 300.0 - 180.0)
        );
        assert_eq!((there.size.width, there.size.height), (320.0, 180.0));
        assert_eq!(from_appkit(there, main), tile);
        // The bottom right of the main display, 16 in.
        let corner = Bounds::new(point(px(1392.0), px(921.0)), size(px(320.0), px(180.0)));
        let there = to_appkit(corner, main);
        assert_eq!(there.origin.y, 16.0, "16 up from the bottom");
        assert_eq!(from_appkit(there, main), corner);
    }
}
