//! The question about a game that doesn't answer, in the game's own window: "The game is busy."
//! with Wait and Close, in a bar of ours over the top of the page. The page can't draw there
//! or press it, and while the bar has the keys the page gets none.
//!
//! By keyboard: the arrows or Tab choose, Return presses what's chosen, Escape waits. Space
//! does nothing here on purpose, and a held key neither: whoever was playing a moment ago has
//! a thumb on it, and must not close the game by that.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use std::cell::{Cell, OnceCell};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSButton, NSEvent, NSMenu, NSResponder, NSTextField, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectView, NSWindowOrderingMode,
};
use objc2_foundation::{NSDictionary, NSObject, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::WKWebView;

use super::TellWindow;
use crate::window::Event;

/// What the bar says, and what a screen reader says as it comes.
const SAYS: &str = "The game is busy.";
const ANNOUNCED: &str = "The game is busy. Wait or close.";
const WAIT: &str = "Wait";
const CLOSE: &str = "Close";

/// The bar's height, and the room at its ends and between its buttons, in points.
const HEIGHT: f64 = 44.0;
const EDGE: f64 = 16.0;
const BETWEEN: f64 = 8.0;

/// The system's numbers for the keys the bar knows.
const RETURN: u16 = 36;
const ENTER: u16 = 76;
const TAB: u16 = 48;
const ESCAPE: u16 = 53;
const LEFT: u16 = 123;
const RIGHT: u16 = 124;

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    fn NSAccessibilityPostNotificationWithUserInfo(
        element: &AnyObject,
        notification: &NSString,
        user_info: Option<&NSDictionary<NSString, AnyObject>>,
    );
    static NSAccessibilityAnnouncementRequestedNotification: &'static NSString;
    static NSAccessibilityAnnouncementKey: &'static NSString;
}

/// What somebody can answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Wait,
    Close,
}

impl Answer {
    fn other(self) -> Answer {
        match self {
            Answer::Wait => Answer::Close,
            Answer::Close => Answer::Wait,
        }
    }
}

struct Ivars {
    tell: TellWindow,
    wait: OnceCell<Retained<NSButton>>,
    close: OnceCell<Retained<NSButton>>,
    /// The one Return presses. It looks like the window's default button.
    chosen: Cell<Answer>,
}

define_class!(
    #[unsafe(super(NSVisualEffectView, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Bar;

    impl Bar {
        #[unsafe(method(acceptsFirstResponder))]
        fn takes_keys(&self) -> bool {
            true
        }

        /// Every key ends here while the bar has them: none is handed on to a page that
        /// would get them all at once when it wakes up.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.isARepeat() {
                return;
            }
            let chosen = self.ivars().chosen.get();
            match event.keyCode() {
                TAB | LEFT | RIGHT => self.choose(chosen.other()),
                RETURN | ENTER => self.answer(chosen),
                ESCAPE => self.answer(Answer::Wait),
                _ => {}
            }
        }

        /// Return presses the chosen button without ever coming to `keyDown:`. Held since
        /// before the question came, it presses nothing either.
        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, event: &NSEvent) -> bool {
            // Safety: the view's own method, with the event it was given.
            let pressed = || -> bool { unsafe { msg_send![super(self), performKeyEquivalent: event] } };
            event.isARepeat() || pressed()
        }

        #[unsafe(method(waitForGame:))]
        fn wait(&self, _from: Option<&AnyObject>) {
            self.answer(Answer::Wait);
        }

        #[unsafe(method(closeGame:))]
        fn close(&self, _from: Option<&AnyObject>) {
            self.answer(Answer::Close);
        }
    }
);

impl Bar {
    /// A bar this wide, with its words, its two buttons, and the same two under the right
    /// button.
    fn new(mtm: MainThreadMarker, tell: TellWindow, width: f64) -> Retained<Bar> {
        let this = mtm.alloc::<Bar>().set_ivars(Ivars {
            tell,
            wait: OnceCell::new(),
            close: OnceCell::new(),
            chosen: Cell::new(Answer::Wait),
        });
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(width, HEIGHT));
        // Safety: the view's own init, on the main thread.
        let this: Retained<Bar> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setMaterial(NSVisualEffectMaterial::HeaderView);
        this.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        let target: &AnyObject = &this;
        let menu = NSMenu::new(mtm);
        let mut right = width - EDGE;
        // The one that changes nothing stands where a window's default button does.
        for (name, action, kept) in [
            (WAIT, sel!(waitForGame:), &this.ivars().wait),
            (CLOSE, sel!(closeGame:), &this.ivars().close),
        ] {
            let name = NSString::from_str(name);
            // Safety: the bar has both methods, and outlives its buttons and its menu.
            let button = unsafe {
                let item = menu.addItemWithTitle_action_keyEquivalent(
                    &name,
                    Some(action),
                    &NSString::new(),
                );
                item.setTarget(Some(target));
                NSButton::buttonWithTitle_target_action(&name, Some(target), Some(action), mtm)
            };
            button.sizeToFit();
            let size = button.frame().size;
            right -= size.width;
            let at = NSPoint::new(right, ((HEIGHT - size.height) / 2.0).round());
            button.setFrame(NSRect::new(at, size));
            button.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            // Safety: a plain setter. The right button on a button gives the same two.
            unsafe { button.setMenu(Some(&menu)) };
            this.addSubview(&button);
            right -= BETWEEN;
            let _ = kept.set(button);
        }
        let says = NSTextField::labelWithString(&NSString::from_str(SAYS), mtm);
        says.sizeToFit();
        let size = says.frame().size;
        let at = NSPoint::new(EDGE, ((HEIGHT - size.height) / 2.0).round());
        says.setFrame(NSRect::new(at, size));
        says.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMaxXMargin);
        this.addSubview(&says);
        // Safety: plain setters. The right button anywhere on the bar gives the same two.
        unsafe {
            this.setMenu(Some(&menu));
            let _: () = msg_send![&*this, setAccessibilityElement: true];
            let _: () = msg_send![&*this, setAccessibilityRole: &*NSString::from_str("AXGroup")];
            let _: () = msg_send![&*this, setAccessibilityLabel: &*NSString::from_str(SAYS)];
        }
        this.choose(Answer::Wait);
        this
    }

    fn button(&self, answer: Answer) -> Option<&NSButton> {
        let kept = match answer {
            Answer::Wait => &self.ivars().wait,
            Answer::Close => &self.ivars().close,
        };
        kept.get().map(|button| &**button)
    }

    fn choose(&self, chosen: Answer) {
        self.ivars().chosen.set(chosen);
        for answer in [Answer::Wait, Answer::Close] {
            let key = if answer == chosen { "\r" } else { "" };
            if let Some(button) = self.button(answer) {
                button.setKeyEquivalent(&NSString::from_str(key));
            }
        }
    }

    fn answer(&self, answer: Answer) {
        (self.ivars().tell)(match answer {
            Answer::Wait => Event::Wait,
            Answer::Close => Event::Leave,
        });
    }
}

/// The question, for as long as it's held.
pub struct Asking {
    bar: Retained<Bar>,
}

impl Asking {
    /// Puts the bar over the top of the page in `view`. `None` where there's no window to
    /// put it in.
    pub fn over(view: &WKWebView, tell: TellWindow) -> Option<Asking> {
        let mtm = MainThreadMarker::new()?;
        // Safety: a plain getter, on the main thread.
        let around = unsafe { view.superview() }?;
        let room = around.bounds();
        let bar = Bar::new(mtm, tell, room.size.width);
        // The top is where the numbers begin, or where they end.
        let (y, stays) = match around.isFlipped() {
            true => (0.0, NSAutoresizingMaskOptions::ViewMaxYMargin),
            false => (
                room.size.height - HEIGHT,
                NSAutoresizingMaskOptions::ViewMinYMargin,
            ),
        };
        bar.setFrameOrigin(NSPoint::new(room.origin.x, room.origin.y + y));
        bar.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | stays);
        around.addSubview_positioned_relativeTo(&bar, NSWindowOrderingMode::Above, None);
        let this = Asking { bar };
        this.announce();
        Some(this)
    }

    /// Whoever reads the screen by ear hears the question as it comes.
    fn announce(&self) {
        let Some(window) = self.bar.window() else {
            return;
        };
        let said: Retained<AnyObject> = Retained::into_super(Retained::into_super(
            NSString::from_str(ANNOUNCED),
        ));
        // Safety: constants and a function of AppKit's, with a window and a dictionary of text.
        unsafe {
            let with = NSDictionary::from_retained_objects(&[NSAccessibilityAnnouncementKey], &[said]);
            NSAccessibilityPostNotificationWithUserInfo(
                &window,
                NSAccessibilityAnnouncementRequestedNotification,
                Some(&with),
            );
        }
    }

    /// Gives the bar the keys, if its window has them. Whether it has them now.
    pub fn take_keys(&self) -> bool {
        let window = self.bar.window();
        window.is_some_and(|window| window.isKeyWindow() && window.makeFirstResponder(Some(&self.bar)))
    }

    /// Presses that button, as a click does: the trial's.
    #[cfg(feature = "trial")]
    pub fn press(&self, answer: Answer) {
        if let Some(button) = self.bar.button(answer) {
            // Safety: a button's own method, on the main thread.
            let _: () = unsafe { msg_send![button, performClick: None::<&AnyObject>] };
        }
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.bar.removeFromSuperview();
    }
}
