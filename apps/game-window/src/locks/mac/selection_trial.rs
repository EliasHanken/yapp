//! For the trial: tries what [`super::selection`] refuses, and sees what opens.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{class, msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSString};

use super::selection::OUTSIDE;
use super::{Locks, listen};
use crate::trial::line;

/// Close every menu the moment it opens, and say that it did. Inside the app that's a wall's
/// work, and it says so itself.
pub fn no_menus() {
    listen("NSMenuDidBeginTrackingNotification", None, |menu| {
        if let Some(menu) = menu
            && !super::alone::stands()
        {
            line("trial menu-opened");
            // Safety: the news is a menu's.
            unsafe { msg_send![menu, cancelTrackingWithoutAnimation] }
        }
    });
}

/// Quit the program as its menu does, once this event is over.
pub fn quit() {
    let none: Option<&AnyObject> = None;
    // Safety: plain calls on the main thread.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![&app, performSelector: sel!(terminate:), withObject: none, afterDelay: 0.0f64];
    }
}

impl Locks {
    /// Press the button that closes the window, once this event is over.
    pub fn press_close(&self) {
        let none: Option<&AnyObject> = None;
        // Safety: plain calls on the main thread.
        unsafe {
            let window: Option<Retained<AnyObject>> = msg_send![&self.view, window];
            if let Some(window) = window {
                let _: () = msg_send![&window, performSelector: sel!(performClose:), withObject: none, afterDelay: 0.0f64];
            }
        }
    }

    /// A key and the left button as macOS hands them to a program that is in front: through
    /// the program itself, and not to the page. The keyboard and the pointer stay as they are.
    pub fn strike(&self) {
        let none: Option<&AnyObject> = None;
        // Safety: plain calls on the main thread, with events made for this window alone.
        unsafe {
            let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
            let window: Retained<AnyObject> = msg_send![&self.view, window];
            let number: isize = msg_send![&window, windowNumber];
            let (key, at) = (NSString::from_str("k"), NSPoint::new(150.0, 100.0));
            for kind in [10usize, 11] {
                let event: Retained<AnyObject> = msg_send![
                    class!(NSEvent), keyEventWithType: kind, location: NSPoint::ZERO,
                    modifierFlags: 0usize, timestamp: 0f64, windowNumber: number, context: none,
                    characters: &*key, charactersIgnoringModifiers: &*key, isARepeat: false,
                    keyCode: 40u16
                ];
                let _: () = msg_send![&app, sendEvent: &*event];
            }
            for kind in [1usize, 2] {
                let event: Retained<AnyObject> = msg_send![
                    class!(NSEvent), mouseEventWithType: kind, location: at, modifierFlags: 0usize,
                    timestamp: 0f64, windowNumber: number, context: none, eventNumber: 0isize,
                    clickCount: 1isize, pressure: 1f32
                ];
                let _: () = msg_send![&app, sendEvent: &*event];
            }
        }
    }

    /// Press the right button in the middle of the page.
    pub fn right_click(&self) {
        let none: Option<&AnyObject> = None;
        // Safety: plain calls on the main thread. The event goes to this view and nowhere else.
        unsafe {
            let window: Retained<AnyObject> = msg_send![&self.view, window];
            let number: isize = msg_send![&window, windowNumber];
            let bounds: NSRect = msg_send![&self.view, bounds];
            let middle = NSPoint::new(bounds.size.width / 2.0, bounds.size.height / 2.0);
            let at: NSPoint = msg_send![&self.view, convertPoint: middle, toView: none];
            for kind in [3usize, 4] {
                let event: Retained<AnyObject> = msg_send![
                    class!(NSEvent), mouseEventWithType: kind, location: at, modifierFlags: 0usize,
                    timestamp: 0f64, windowNumber: number, context: none, eventNumber: 0isize,
                    clickCount: 1isize, pressure: 1f32
                ];
                match kind {
                    3 => {
                        let _: () = msg_send![&self.view, rightMouseDown: &*event];
                        let _: () = msg_send![&self.view, quickLookWithEvent: &*event];
                    }
                    _ => msg_send![&self.view, rightMouseUp: &*event],
                }
            }
        }
    }

    /// What the page's selection could be handed to, and how many windows there are.
    pub fn selection(&self) {
        let none: Option<&AnyObject> = None;
        // WebKit knows text by its old name here.
        let text = NSString::from_str("NSStringPboardType");
        // Safety: plain calls on the main thread; what isn't public is checked for first.
        let (services, drag, press, writing, windows, sheet) = unsafe {
            let services: Option<Retained<AnyObject>> =
                msg_send![&self.view, validRequestorForSendType: &*text, returnType: none];
            let drag: usize = msg_send![
                &self.view, draggingSession: none, sourceOperationMaskForDraggingContext: OUTSIDE
            ];
            let kind = 0isize;
            let press: Option<Retained<AnyObject>> = msg_send![
                &self.view, _immediateActionAnimationControllerForHitTestResult: none,
                withType: kind, userData: none
            ];
            let writing = self
                .view
                .respondsToSelector(sel!(writingToolsBehavior))
                .then(|| -> isize { msg_send![&self.view, writingToolsBehavior] });
            let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
            let windows: Retained<AnyObject> = msg_send![&app, windows];
            let windows: usize = msg_send![&windows, count];
            let window: Retained<AnyObject> = msg_send![&self.view, window];
            let sheet: Option<Retained<AnyObject>> = msg_send![&window, attachedSheet];
            (services, drag, press, writing, windows, sheet)
        };
        line(&format!(
            "trial selection {{\"services\":{},\"drag\":{drag},\"press\":{},\"writing\":{},\
             \"windows\":{windows},\"sheet\":{}}}",
            services.is_some(),
            press.is_none(),
            writing.map_or("null".to_owned(), |behavior| behavior.to_string()),
            sheet.is_some(),
        ));
    }
}
