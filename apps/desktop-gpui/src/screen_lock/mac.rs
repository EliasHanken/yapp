//! macOS posts `com.apple.screenIsLocked` to every app. It isn't in Apple's
//! documentation, but has been there for years and is what others use; if it ever went
//! away, the camera would stay on behind a lock screen, with the system's own light.
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

use objc2::rc::Retained;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationSuspensionBehavior, NSObject,
    ns_string,
};

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and this one has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "YAPPScreenLock"]
    #[ivars = Box<dyn Fn()>]
    struct Observer;

    impl Observer {
        // SAFETY: a notification observer's method takes the notification and returns
        // nothing.
        #[unsafe(method(screenLocked:))]
        fn screen_locked(&self, _: &NSNotification) {
            (self.ivars())();
        }
    }
);

impl Observer {
    fn new(locked: Box<dyn Fn()>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(locked);
        // SAFETY: NSObject's `init`, on an object whose variables are set.
        unsafe { msg_send![super(this), init] }
    }
}

/// Call `locked` each time the screen locks, on the main thread, while the app runs.
/// Called on the main thread.
pub(super) fn watch(locked: impl Fn() + 'static) {
    let observer = Observer::new(Box::new(locked));
    // Delivered at once: the default holds notifications back while another app is in
    // front, which would leave the camera on.
    // SAFETY: the observer has that method, taking a notification, and lives on below.
    unsafe {
        NSDistributedNotificationCenter::defaultCenter()
            .addObserver_selector_name_object_suspensionBehavior(
                &observer,
                sel!(screenLocked:),
                Some(ns_string!("com.apple.screenIsLocked")),
                None,
                NSNotificationSuspensionBehavior::DeliverImmediately,
            );
    }
    // The center doesn't keep its observers: this one lives as long as the app.
    std::mem::forget(observer);
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn the_method_macos_calls_passes_the_news_on() {
        let told = Rc::new(Cell::new(0));
        let count = told.clone();
        let observer = Observer::new(Box::new(move || count.set(count.get() + 1)));
        // SAFETY: a notification of no one's, made here and handed to the method.
        unsafe {
            let news = NSNotification::notificationWithName_object(ns_string!("test"), None);
            let _: () = msg_send![&observer, screenLocked: &*news];
        }
        assert_eq!(told.get(), 1);
    }
}
