//! What a popped-out tile needs from the system. The real ones are put in place only by
//! `lib.rs`, and only where a window can float over other apps without taking the
//! keyboard and be left out of what you share: where there are none, nothing offers to
//! pop a tile out. Tests put their own in, so none of them opens a window on a screen.
//!
//! Places are in points on the desktop, counted from the top left of the main display,
//! downward: GPUI's own count is per display on macOS, which won't do for a tile dragged
//! from one to the next.

// Only the Mac, Windows and `look` make these: elsewhere they are named and never made.
#![cfg_attr(
    not(any(target_os = "macos", windows, test, feature = "drawing-bench")),
    allow(dead_code)
)]

use std::rc::Rc;

use gpui::{App, Bounds, Global, Pixels, Point, Window};

/// A display, as far as placing a tile cares.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Display {
    /// What the system calls it: how a tile's display is remembered.
    pub name: String,
    /// All of it.
    pub all: Bounds<Pixels>,
    /// What it has free: without the menu bar and the Dock.
    pub room: Bounds<Pixels>,
}

/// Puts a tile's window somewhere on the desktop.
pub(crate) type Place = Rc<dyn Fn(Bounds<Pixels>)>;

/// A tile's window, floating.
#[derive(Clone)]
pub(crate) struct Floating {
    /// Put it here on the desktop, and show it if it isn't shown yet. Run it outside of
    /// any window's update: the system tells GPUI at once.
    pub place: Place,
    /// Have this point of it, from its top left, come under the pointer: a step of a drag
    /// where the system has no way of its own ([`Ports::drag`]). Run it as `place`.
    pub carry: Rc<dyn Fn(Point<Pixels>)>,
    /// Where it is now.
    pub at: Rc<dyn Fn() -> Option<Bounds<Pixels>>>,
}

#[derive(Clone)]
pub(crate) struct Ports {
    /// Make this window, not yet shown, one that floats: over other apps and their full
    /// screens, on every desktop, also while YAPP is hidden; never taking the keyboard
    /// unless asked; and left out of pictures of the screen where the system can.
    pub float: fn(&Window) -> Option<Floating>,
    /// The displays there are now, the main one first.
    pub displays: fn() -> Vec<Display>,
    /// Where the pointer is.
    pub pointer: fn() -> Option<Point<Pixels>>,
    /// The system's own way to have the window come along with the pointer until the button
    /// is let go, without giving it the keyboard. None: it has none, and YAPP carries the
    /// tile there step by step ([`Floating::carry`]).
    pub drag: Option<fn(&Window)>,
    /// Whether the mouse's main button is held down: in any app on a Mac, on a tile on
    /// Windows.
    pub held: fn() -> bool,
    /// Whether the pointer is on the window, where GPUI knows that and draws the window
    /// again when it changes, but sends no `MouseExitEvent` (Windows). None: it sends one.
    pub pointed_at: Option<fn(&Window) -> bool>,
    /// Give the window the keyboard, without bringing YAPP's own to the front. Asked for
    /// only by "Go to its window" and "Go to a popped-out tile".
    pub give_keyboard: fn(&Window),
}

impl Global for Ports {}

/// This system's own, where a window can float as a tile must.
pub(crate) fn of_this_system() -> Option<Ports> {
    #[cfg(target_os = "macos")]
    return Some(super::mac::ports());
    #[cfg(windows)]
    return super::windows::ports();
    #[cfg(not(any(target_os = "macos", windows)))]
    None
}

/// Put `ports` in place, before the first window opens.
pub(crate) fn install(ports: Ports, cx: &mut App) {
    cx.set_global(ports);
}

/// The ports, where this system has them.
pub(super) fn ports(cx: &App) -> Option<Ports> {
    cx.try_global::<Ports>().cloned()
}
