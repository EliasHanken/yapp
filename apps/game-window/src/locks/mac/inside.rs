//! A game inside the app's window. This program keeps its window, but far off every display
//! and see-through; the app has macOS show the window's picture in a place of its own, by the
//! number macOS gives it. No picture is copied, and the page stays behind all its walls here.
//!
//! The number, and a few calls round it, are private to Apple. Each is looked for, and only a
//! macOS where somebody saw the picture counts: when one of them changes, the place may stay
//! empty without any error. Everywhere else the game has a window of its own.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use std::mem::transmute;
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicU8, Ordering};

use block2::RcBlock;
use objc2::ffi::{class_addMethod, method_getTypeEncoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{ClassType as _, MainThreadMarker, class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSScreen, NSWindow,
    NSWindowCollectionBehavior, NSWindowDidBecomeKeyNotification, NSWindowDidResignKeyNotification,
};
use objc2_foundation::{NSNotificationCenter, NSPoint, NSProcessInfo, NSRect, NSSize, NSString};
use objc2_web_kit::WKWebView;
use winit::window::Window;
use yapp_web_game::link::inside::{
    Act, At, Button, Held, Key, Mouse, PictureId, Place, Press, Scroll,
};

use super::{Locks, alone};
use crate::hands::Give;
use crate::window::{Fault, Limits};

/// The macOS versions on which somebody saw a game inside the app. Add one after looking.
const SEEN_ON: &[isize] = &[27];

/// Off every display, wherever they stand.
const AWAY: NSPoint = NSPoint::new(20_000.0, -20_000.0);

/// Whether the window says it has the keys. Inside the app macOS gives them to the app, and
/// a page that isn't told otherwise believes it has none.
static KEYS: AtomicU8 = AtomicU8::new(AS_USUAL);
const AS_USUAL: u8 = 0;
const WITHOUT: u8 = 1;
const WITH: u8 = 2;

/// Whether a game can be inside the app on this Mac, or why not.
pub fn fits_inside(limits: Limits) -> Result<(), String> {
    let system = NSProcessInfo::processInfo().operatingSystemVersion();
    let system = match limits.fault {
        Some(Fault::System) => 0,
        _ => system.majorVersion,
    };
    if !SEEN_ON.contains(&system) && !limits.any_system {
        return Err(format!("nobody has looked at it on macOS {system}"));
    }
    let there = |class: &std::ffi::CStr, needed: &[Sel]| {
        let class = AnyClass::get(class);
        needed
            .iter()
            .all(|call| class.is_some_and(|c| c.responds_to(*call)))
    };
    let view = [
        sel!(_setWindowOcclusionDetectionEnabled:),
        sel!(_setOverrideDeviceScaleFactor:),
        sel!(_setPageMuted:),
        sel!(_doAfterNextPresentationUpdate:),
    ];
    let all = there(c"WKWebView", &view)
        && there(c"CALayer", &[sel!(context)])
        && there(c"CAContext", &[sel!(contextId)])
        && alone::can_be();
    match all && limits.fault != Some(Fault::Calls) {
        true => Ok(()),
        false => Err("this macOS lacks a call it takes".into()),
    }
}

/// The window while its game is inside the app.
pub struct Inside {
    window: Retained<NSWindow>,
    view: Retained<WKWebView>,
    /// Where the window was before, if it was anywhere.
    before: Option<NSRect>,
    limits: Limits,
    /// Keeps the keyboard and the pointer from the page, for as long as it's here.
    deaf: Option<Retained<AnyObject>>,
}

/// What macOS itself hands this program goes to nobody. The page hears only what the app says,
/// which goes to its view and not through here. A window that had the keys may have them for a
/// moment longer, and what was struck before waits in line: somebody types in the app by then.
fn hear_nothing_real() -> Option<Retained<AnyObject>> {
    let nothing = RcBlock::new(|_: NonNull<NSEvent>| -> *mut NSEvent { null_mut() });
    let real = NSEventMask::KeyDown
        | NSEventMask::KeyUp
        | NSEventMask::FlagsChanged
        | NSEventMask::LeftMouseDown
        | NSEventMask::LeftMouseUp
        | NSEventMask::RightMouseDown
        | NSEventMask::RightMouseUp
        | NSEventMask::OtherMouseDown
        | NSEventMask::OtherMouseUp
        | NSEventMask::ScrollWheel;
    // Safety: on the main thread, with a block AppKit copies.
    unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(real, &nothing) }
}

impl Inside {
    /// Takes the window out of sight and its picture into the app. `seen`: it was on screen.
    pub fn enter(
        locks: &Locks,
        frame: &Window,
        place: Place,
        seen: bool,
        limits: Limits,
    ) -> Result<Inside, String> {
        let window = locks.view.window().ok_or("the page has no window")?;
        say_who_has_the_keys(&window)?;
        let deaf = match limits.walls {
            true => Some(hear_nothing_real().ok_or("the keyboard can't be kept from it")?),
            false => None,
        };
        let this = Inside {
            deaf,
            before: seen.then(|| window.frame()),
            window,
            view: locks.view.clone(),
            limits,
        };
        let window = &this.window;
        // First of all: nothing of what follows shows.
        window.setAlphaValue(0.0);
        window.setIgnoresMouseEvents(true);
        if let Err(why) = alone::begin(window, &locks.tell) {
            this.leave(frame);
            return Err(why);
        }
        frame.set_decorations(false);
        window.setFrameOrigin(AWAY);
        window.setExcludedFromWindowsMenu(true);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        KEYS.store(WITHOUT, Ordering::Relaxed);
        // Covered or not, it goes on drawing: `shown` says when nobody looks.
        this.watch_for_covering(false);
        this.place(place);
        window.orderBack(None);
        if seen && let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            super::in_dock(false);
            // The keys can't stay with a window that isn't there.
            app.deactivate();
        }
        Ok(this)
    }

    /// Gives the window its frame and its place on the screen back. Its page stays as it is.
    /// It isn't in front of what somebody works in, and has no keys.
    pub fn leave(mut self, frame: &Window) {
        if let Some(deaf) = self.deaf.take() {
            // Safety: the one it was given for, once.
            unsafe { NSEvent::removeMonitor(&deaf) };
        }
        alone::end(&self.window);
        KEYS.store(AS_USUAL, Ordering::Relaxed);
        // The trial's window is behind all others, and its page goes on.
        self.watch_for_covering(!self.limits.quiet);
        self.sharpness(0.0);
        let window = &self.window;
        window.orderOut(None);
        window.setCollectionBehavior(NSWindowCollectionBehavior::Default);
        window.setExcludedFromWindowsMenu(false);
        frame.set_decorations(true);
        let screens = MainThreadMarker::new().map(NSScreen::screens);
        let screens: Vec<_> = screens.iter().flatten().map(|s| s.visibleFrame()).collect();
        // The trial's windows stay on the display it was given.
        #[cfg(feature = "trial")]
        let home = MainThreadMarker::new().and_then(super::windows_trial::home);
        #[cfg(feature = "trial")]
        let screens = home.map_or(screens, |home| vec![home]);
        let (width, height) = crate::window::OWN_SIZE;
        let usual = NSRect::new(NSPoint::ZERO, NSSize::new(width, height));
        let usual = window.frameRectForContentRect(usual).size;
        window.setFrame_display(own_frame(self.before, usual, &screens), false);
        window.setIgnoresMouseEvents(false);
        window.setAlphaValue(1.0);
        window.orderFront(None);
    }

    /// The number of the window's picture now. It can change, so it's asked for again.
    pub fn picture(&self) -> Option<PictureId> {
        if self.limits.fault == Some(Fault::Number) {
            return None;
        }
        // Safety: private getters that `fits_inside` looked for; a layer in no window has none.
        let number: u32 = unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![&self.view, layer];
            let context: Option<Retained<AnyObject>> = msg_send![&*layer?, context];
            msg_send![&*context?, contextId]
        };
        PictureId::new(number)
    }

    pub fn place(&self, place: Place) {
        let size = NSSize::new(place.width(), place.height());
        // Safety: plain class methods, on the main thread: the size changes in one go.
        unsafe {
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: true];
        }
        self.sharpness(place.scale());
        self.window.setContentSize(size);
        self.view.setFrame(NSRect::new(NSPoint::ZERO, size));
        // Safety: as above.
        unsafe {
            let _: () = msg_send![class!(CATransaction), commit];
        }
    }

    /// Whether anybody sees it. Put away, the page knows it's hidden and draws nothing, and the
    /// app keeps showing its last picture.
    pub fn shown(&self, shown: bool) {
        alone::put_away_the_rest(&self.window);
        match shown {
            true => self.window.orderBack(None),
            false => self.window.orderOut(None),
        }
    }

    pub fn keys(&self, has: bool) {
        KEYS.store(if has { WITH } else { WITHOUT }, Ordering::Relaxed);
        self.window.makeFirstResponder(Some(&self.view));
        // Safety: constants of the system's.
        let news = unsafe {
            match has {
                true => NSWindowDidBecomeKeyNotification,
                false => NSWindowDidResignKeyNotification,
            }
        };
        // Safety: the window itself is what this news is about.
        unsafe {
            NSNotificationCenter::defaultCenter()
                .postNotificationName_object(news, Some(&self.window));
        }
    }

    /// Hands the page a key, a press or a scroll, as macOS would.
    pub fn give(&self, give: &Give) {
        match give {
            Give::Key(key) => self.key(key),
            Give::Mouse { mouse, drags } => self.mouse(mouse, *drags),
            Give::Scroll(scroll) => self.scroll(scroll),
        }
    }

    fn key(&self, key: &Key) {
        let kind = match key.press {
            _ if is_modifier(key.code) => NSEventType::FlagsChanged,
            Press::Up => NSEventType::KeyUp,
            Press::Down | Press::Again => NSEventType::KeyDown,
        };
        let none: Option<&AnyObject> = None;
        // Safety: a plain maker with values of the right kinds, on the main thread.
        let event: Option<Retained<NSEvent>> = unsafe {
            msg_send![class!(NSEvent),
                keyEventWithType: kind,
                location: NSPoint::new(0.0, 0.0),
                modifierFlags: flags(key.held),
                timestamp: now(),
                windowNumber: self.window.windowNumber(),
                context: none,
                characters: &*NSString::from_str(&key.text),
                charactersIgnoringModifiers: &*NSString::from_str(&key.plain),
                isARepeat: key.press == Press::Again,
                keyCode: key.code]
        };
        let Some(event) = event else { return };
        match kind {
            NSEventType::FlagsChanged => self.view.flagsChanged(&event),
            NSEventType::KeyUp => self.view.keyUp(&event),
            _ => self.view.keyDown(&event),
        }
    }

    fn mouse(&self, mouse: &Mouse, drags: Option<Button>) {
        // A plain move has to be the real pointer's for WebKit to hear it. A drag without a
        // button down is one to the page.
        let (button, clicks) = match mouse.act {
            Act::Down(button, clicks) | Act::Up(button, clicks) => (button, clicks),
            Act::Move => (drags.unwrap_or(Button::Left), 0),
        };
        let at = self.to_window(mouse.at);
        let view = &self.view;
        use NSEventType as Is;
        let (kind, tell): (_, fn(&WKWebView, &NSEvent)) = match (button, mouse.act) {
            (Button::Left, Act::Down(..)) => (Is::LeftMouseDown, |v, e| v.mouseDown(e)),
            (Button::Left, Act::Up(..)) => (Is::LeftMouseUp, |v, e| v.mouseUp(e)),
            (Button::Left, Act::Move) => (Is::LeftMouseDragged, |v, e| v.mouseDragged(e)),
            (Button::Right, Act::Down(..)) => (Is::RightMouseDown, |v, e| v.rightMouseDown(e)),
            (Button::Right, Act::Up(..)) => (Is::RightMouseUp, |v, e| v.rightMouseUp(e)),
            (Button::Right, Act::Move) => (Is::RightMouseDragged, |v, e| v.rightMouseDragged(e)),
            (Button::Middle, Act::Down(..)) => (Is::OtherMouseDown, |v, e| v.otherMouseDown(e)),
            (Button::Middle, Act::Up(..)) => (Is::OtherMouseUp, |v, e| v.otherMouseUp(e)),
            (Button::Middle, Act::Move) => (Is::OtherMouseDragged, |v, e| v.otherMouseDragged(e)),
        };
        if button == Button::Middle {
            if let Some(event) = events::middle(kind, clicks, at, flags(mouse.held)) {
                tell(view, &event);
            }
            return;
        }
        let none: Option<&AnyObject> = None;
        // Safety: a plain maker with values of the right kinds, on the main thread.
        let event: Option<Retained<NSEvent>> = unsafe {
            msg_send![class!(NSEvent),
                mouseEventWithType: kind,
                location: at,
                modifierFlags: flags(mouse.held),
                timestamp: now(),
                windowNumber: self.window.windowNumber(),
                context: none,
                eventNumber: 0isize,
                clickCount: isize::from(clicks),
                pressure: if matches!(mouse.act, Act::Up(..)) { 0.0f32 } else { 1.0 }]
        };
        if let Some(event) = event {
            tell(view, &event);
        }
    }

    fn scroll(&self, scroll: &Scroll) {
        let (at, held) = (self.to_window(scroll.at), flags(scroll.held));
        if let Some(event) = events::wheel(scroll.right, scroll.down, at, held) {
            self.view.scrollWheel(&event);
        }
    }

    /// AppKit counts from the lower left.
    fn to_window(&self, at: At) -> NSPoint {
        NSPoint::new(at.x, self.view.bounds().size.height - at.y)
    }

    fn watch_for_covering(&self, watch: bool) {
        // Safety: a private setter that `fits_inside` looked for.
        unsafe {
            let _: () = msg_send![&self.view, _setWindowOcclusionDetectionEnabled: watch];
        }
    }

    /// How many pixels the page has for a point; 0 is as its own window's screen has it.
    fn sharpness(&self, scale: f64) {
        // Safety: a private setter that `fits_inside` looked for.
        unsafe {
            let _: () = msg_send![&self.view, _setOverrideDeviceScaleFactor: scale];
        }
    }
}

/// Where a window of its own stands: where it was `before`, if somebody can still take hold of
/// it there. Else in the middle of the first of the `screens`: the one it was on may be gone.
fn own_frame(before: Option<NSRect>, usual: NSSize, screens: &[NSRect]) -> NSRect {
    /// So much of its title bar has to be on a screen, across and down.
    const BAR: (f64, f64) = (80.0, 20.0);
    let shared = |from: f64, length: f64, other: f64, others: f64| {
        (from + length).min(other + others) - from.max(other)
    };
    let in_reach = |frame: &NSRect| {
        let top = frame.origin.y + frame.size.height - BAR.1;
        screens.iter().any(|on| {
            let across = shared(frame.origin.x, frame.size.width, on.origin.x, on.size.width);
            let down = shared(top, BAR.1, on.origin.y, on.size.height);
            across >= BAR.0 && down >= BAR.1
        })
    };
    if let Some(before) = before.filter(in_reach) {
        return before;
    }
    let size = before.map_or(usual, |before| before.size);
    let Some(first) = screens.first() else {
        return NSRect::new(NSPoint::ZERO, size);
    };
    let width = size.width.min(first.size.width);
    let height = size.height.min(first.size.height);
    let middle = NSPoint::new(
        first.origin.x + ((first.size.width - width) / 2.0).round(),
        first.origin.y + ((first.size.height - height) / 2.0).round(),
    );
    NSRect::new(middle, NSSize::new(width, height))
}

/// Shift, Control, Option and Caps Lock, left and right.
fn is_modifier(code: u16) -> bool {
    (56..=62).contains(&code)
}

fn flags(held: Held) -> NSEventModifierFlags {
    let mut flags = NSEventModifierFlags::empty();
    flags.set(NSEventModifierFlags::Shift, held.shift);
    flags.set(NSEventModifierFlags::Control, held.control);
    flags.set(NSEventModifierFlags::Option, held.option);
    flags.set(NSEventModifierFlags::CapsLock, held.caps_lock);
    flags
}

fn now() -> f64 {
    NSProcessInfo::processInfo().systemUptime()
}

/// Has the window answer whether it has the keys with [`KEYS`]. winit made its class for this
/// program's windows alone.
fn say_who_has_the_keys(window: &NSWindow) -> Result<(), String> {
    extern "C-unwind" fn is_key(this: &AnyObject, _: Sel) -> Bool {
        match KEYS.load(Ordering::Relaxed) {
            // Safety: the window's own answer.
            AS_USUAL => unsafe { msg_send![super(this, NSWindow::class()), isKeyWindow] },
            says => (says == WITH).into(),
        }
    }
    // Safety: the same arguments and answer as the method whose place it takes. An
    // `extern "C-unwind"` function is what a method is.
    unsafe {
        let answer = transmute::<extern "C-unwind" fn(&AnyObject, Sel) -> Bool, Imp>(is_key);
        let class: &AnyClass = msg_send![window, class];
        let ours = class.instance_method(sel!(isKeyWindow));
        if ours.is_some_and(|ours| ours.implementation() as usize == answer as usize) {
            return Ok(());
        }
        let usual = NSWindow::class().instance_method(sel!(isKeyWindow));
        let kinds = method_getTypeEncoding(usual.ok_or("a window without isKeyWindow")?);
        let class = std::ptr::from_ref(class).cast_mut();
        match class_addMethod(class, sel!(isKeyWindow), answer, kinds).as_bool() {
            true => Ok(()),
            false => Err("isKeyWindow is somebody else's".into()),
        }
    }
}

/// The events AppKit makes only out of one of the system's: a scroll, and the middle button.
/// They're handed to the page and to nobody else, so macOS asks no permission.
mod events {
    use std::ffi::c_void;

    use objc2::rc::Retained;
    use objc2::{Encoding, RefEncode, class, msg_send};
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::{NSPoint, NSRect};

    /// Only ever behind a pointer.
    #[repr(C)]
    struct CGEvent {
        _hidden: [u8; 0],
    }

    // Safety: how the system names what the pointer leads to.
    unsafe impl RefEncode for CGEvent {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreateScrollWheelEvent2(
            source: *const c_void,
            unit: u32,
            wheels: u32,
            down: i32,
            right: i32,
            third: i32,
        ) -> *mut CGEvent;
        fn CGEventCreateMouseEvent(
            source: *const c_void,
            kind: u32,
            at: NSPoint,
            button: u32,
        ) -> *mut CGEvent;
        fn CGEventSetIntegerValueField(event: *mut CGEvent, field: u32, value: i64);
        fn CGEventSetLocation(event: *mut CGEvent, at: NSPoint);
        fn CGEventSetFlags(event: *mut CGEvent, flags: u64);
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> NSRect;
        fn CFRelease(object: *const c_void);
    }

    const NO_SOURCE: *const c_void = std::ptr::null();

    /// `right` and `down` in points, whole ones: it takes no others.
    pub fn wheel(
        right: f64,
        down: f64,
        at: NSPoint,
        held: NSEventModifierFlags,
    ) -> Option<Retained<NSEvent>> {
        const IN_POINTS: u32 = 0;
        const WHEELS: u32 = 2;
        let (right, down) = (right as i32, down as i32);
        // Safety: it needs nothing without a source, and `finished` releases it.
        unsafe {
            let made = CGEventCreateScrollWheelEvent2(NO_SOURCE, IN_POINTS, WHEELS, down, right, 0);
            finished(made, at, held)
        }
    }

    pub fn middle(
        kind: NSEventType,
        clicks: u8,
        at: NSPoint,
        held: NSEventModifierFlags,
    ) -> Option<Retained<NSEvent>> {
        const MIDDLE: u32 = 2;
        const CLICKS: u32 = 1;
        // Safety: it needs nothing without a source, both kinds are numbered alike, and
        // `finished` releases it.
        unsafe {
            let made = CGEventCreateMouseEvent(NO_SOURCE, kind.0 as u32, at, MIDDLE);
            if !made.is_null() {
                CGEventSetIntegerValueField(made, CLICKS, clicks.into());
            }
            finished(made, at, held)
        }
    }

    /// The event for the page, `at` a point of its window from below.
    ///
    /// # Safety
    /// `made` is an event just made, or null. It's released here.
    unsafe fn finished(
        made: *mut CGEvent,
        at: NSPoint,
        held: NSEventModifierFlags,
    ) -> Option<Retained<NSEvent>> {
        if made.is_null() {
            return None;
        }
        // Safety: a live event, released once the one made of it holds it.
        unsafe {
            // It's in no window, so its place counts from below the main display; the system
            // counts from above.
            let screen = CGDisplayBounds(CGMainDisplayID()).size.height;
            CGEventSetLocation(made, NSPoint::new(at.x, screen - at.y));
            CGEventSetFlags(made, held.0 as u64);
            let made = made.cast_const();
            let event = msg_send![class!(NSEvent), eventWithCGEvent: made];
            CFRelease(made.cast());
            event
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
    }

    const USUAL: NSSize = NSSize::new(900.0, 728.0);

    #[test]
    fn a_window_goes_back_to_where_it_was_if_that_is_still_there() {
        let first = rect(0.0, 80.0, 1500.0, 850.0);
        let second = rect(1500.0, 0.0, 1920.0, 1080.0);
        let on_the_second = rect(1700.0, 200.0, 600.0, 500.0);
        let go = |before, screens: &[NSRect]| own_frame(before, USUAL, screens);
        assert_eq!(go(Some(on_the_second), &[first, second]), on_the_second);
        // The second screen is unplugged: the middle of the first, as large as it was.
        let middle = rect(450.0, 255.0, 600.0, 500.0);
        assert_eq!(go(Some(on_the_second), &[first]), middle);
        // Half off the screen it stays, as long as its bar can be reached.
        let half_off = rect(-400.0, 100.0, 600.0, 500.0);
        assert_eq!(go(Some(half_off), &[first]), half_off);
        for lost in [
            rect(-560.0, 100.0, 600.0, 500.0),
            rect(100.0, 500.0, 600.0, 500.0),
            rect(100.0, -480.0, 600.0, 500.0),
        ] {
            assert_eq!(go(Some(lost), &[first]), middle, "{lost:?}");
        }
    }

    #[test]
    fn one_that_was_nowhere_stands_in_the_middle_and_fits() {
        let own = |screens: &[NSRect]| own_frame(None, USUAL, screens);
        let large = rect(-1920.0, 0.0, 1920.0, 1080.0);
        assert_eq!(own(&[large]), rect(-1410.0, 176.0, 900.0, 728.0));
        let small = rect(0.0, 0.0, 800.0, 600.0);
        assert_eq!(own(&[small]), small);
        assert_eq!(own(&[]), rect(0.0, 0.0, 900.0, 728.0));
    }
}
