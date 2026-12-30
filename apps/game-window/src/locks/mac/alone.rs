//! While a game is inside the app, no other window of this program shows. A list to choose from,
//! a calendar, the colours, the words for a field, a tooltip and "please fill this in" are all
//! windows or menus of macOS's own. They'd stand somewhere on the screen, outside the place the
//! app framed for the game, with words the page chose.
//!
//! Every window is shown by one method, so the refusal stands there and not at each kind. An
//! open menu also stops everything else until it's closed, so it's closed as it opens.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use std::cell::{Cell, OnceCell};
use std::ffi::CStr;
use std::mem::transmute;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{ClassType as _, MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSApplication, NSWindow};
use objc2_foundation::{NSArray, NSRunLoopCommonModes, NSString};

use super::{TellWindow, listen};
use crate::window::Event;

/// Shows a window above or below others. Private, and all the public ways end in it: seen on
/// macOS 27 with a window, a child of one, a popover, the colours and a menu.
fn shows() -> Sel {
    sel!(_reallyDoOrderWindowAboveOrBelow:)
}

/// Whether it's there, and takes and answers what [`stand`] says it does: put in the place of
/// one with other arguments, ours would read whatever lies there.
pub fn can_be() -> bool {
    let method = NSWindow::class().instance_method(shows());
    method.is_some_and(|method| {
        let how = method.argument_type(2);
        let how = how.as_deref().map(CStr::to_bytes).unwrap_or_default();
        method.arguments_count() == 3
            && method.return_type().to_bytes() == b"v"
            && matches!(how.first(), Some(b'@' | b'^'))
    })
}

thread_local! {
    /// The one window that may show. `None`: any.
    static ONLY: Cell<Option<NonNull<NSWindow>>> = const { Cell::new(None) };
    static USUAL: OnceCell<(Imp, TellWindow)> = const { OnceCell::new() };
}

#[cfg(feature = "trial")]
pub fn stands() -> bool {
    ONLY.get().is_some()
}

/// From here on only `window` shows, until [`end`].
pub fn begin(window: &NSWindow, tell: &TellWindow) -> Result<(), String> {
    USUAL.with(|usual| match usual.get() {
        Some(_) => Ok(()),
        None => stand().map(|usual_way| drop(usual.set((usual_way, tell.clone())))),
    })?;
    ONLY.set(Some(NonNull::from(window)));
    put_away_the_rest(window);
    Ok(())
}

pub fn end(window: &NSWindow) {
    // One that was refused would come with the window it belongs to.
    put_away_the_rest(window);
    ONLY.set(None);
}

/// Every other window, open or refused. One that was refused still belongs to `window`, and
/// the system would show it together with it the next time.
pub fn put_away_the_rest(window: &NSWindow) {
    if let Some(mtm) = MainThreadMarker::new() {
        let all = NSApplication::sharedApplication(mtm).windows();
        let others = all.iter().filter(|other| &**other != window);
        others
            .filter(|other| other.isVisible())
            .for_each(|other| other.orderOut(None));
    }
    // Safety: plain calls on the main thread, with windows AppKit keeps.
    unsafe {
        let children: Option<Retained<NSArray<NSWindow>>> = msg_send![window, childWindows];
        for child in children.iter().flat_map(|children| children.iter()) {
            window.removeChildWindow(&child);
            child.orderOut(None);
        }
    }
}

/// Puts the refusal in the method's place, for good, and hands back what was there.
fn stand() -> Result<Imp, String> {
    extern "C-unwind" fn show(this: &NSWindow, way: Sel, how: *mut AnyObject) {
        let only = ONLY.get();
        if only.is_some_and(|only| only != NonNull::from(this)) {
            // Safety: a plain getter.
            let kind: Retained<NSString> = unsafe { msg_send![this, className] };
            return refused(&kind.to_string());
        }
        let Some(usual) = USUAL.with(|usual| usual.get().map(|(usual, _)| *usual)) else {
            return;
        };
        // Safety: AppKit's own method, with what it was called with.
        unsafe {
            let usual =
                transmute::<Imp, extern "C-unwind" fn(&NSWindow, Sel, *mut AnyObject)>(usual);
            usual(this, way, how);
        }
    }
    let method = NSWindow::class().instance_method(shows());
    let method = method.ok_or("this macOS shows windows in another way")?;
    // Safety: the same arguments as the method whose place it takes, and no answer. An
    // `extern "C-unwind"` function is what a method is.
    let usual = unsafe {
        method.set_implementation(transmute::<
            extern "C-unwind" fn(&NSWindow, Sel, *mut AnyObject),
            Imp,
        >(show))
    };
    listen("NSMenuDidBeginTrackingNotification", None, |menu| {
        if let Some(menu) = menu
            && ONLY.get().is_some()
        {
            refused("menu");
            close(menu);
        }
    });
    Ok(usual)
}

fn refused(what: &str) {
    let tell = USUAL.with(|usual| usual.get().map(|(_, tell)| tell.clone()));
    if let Some(tell) = tell {
        tell(Event::Refused("window", what.to_owned()));
    }
}

/// Close a menu that is just opening, once it has opened: before that, the word to close is
/// lost, and it would hold everything up for ever.
fn close(menu: &AnyObject) {
    for later in [0.0f64, 0.2] {
        let none: Option<&AnyObject> = None;
        // Safety: the menu lives until it has been called. In every mode, as a menu has its own.
        unsafe {
            let modes = NSArray::from_slice(&[NSRunLoopCommonModes]);
            let _: () = msg_send![menu, performSelector: sel!(cancelTrackingWithoutAnimation),
                withObject: none, afterDelay: later, inModes: &*modes];
        }
    }
}
