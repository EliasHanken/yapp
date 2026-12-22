//! macOS posts `com.apple.screenIsLocked` to every app. It isn't in Apple's
//! documentation, but has been there for years and is what others use; if it ever went
//! away, the camera would stay on behind a lock screen, with the system's own light, until
//! the screen sleeps. Sleep, of the Mac or its screens alone, and another user taking the
//! screen are `NSWorkspace`'s to tell, as Apple documents.
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

use objc2::rc::Retained;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceScreensDidSleepNotification,
    NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationSuspensionBehavior, NSObject,
    ns_string,
};

use crate::lifecycle::PutAway;

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and this one has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "YAPPScreenLock"]
    #[ivars = Box<dyn Fn(PutAway)>]
    struct Observer;

    // SAFETY: a notification observer's methods take the notification and return nothing.
    impl Observer {
        #[unsafe(method(screenLocked:))]
        fn screen_locked(&self, _: &NSNotification) {
            (self.ivars())(PutAway::ScreenLocked);
        }

        #[unsafe(method(asleep:))]
        fn asleep(&self, _: &NSNotification) {
            (self.ivars())(PutAway::Asleep);
        }

        #[unsafe(method(switchedUser:))]
        fn switched_user(&self, _: &NSNotification) {
            (self.ivars())(PutAway::SwitchedUser);
        }
    }
);

impl Observer {
    fn new(tell: Box<dyn Fn(PutAway)>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(tell);
        // SAFETY: NSObject's `init`, on an object whose variables are set.
        unsafe { msg_send![super(this), init] }
    }

    /// Hear of locks. Delivered at once: the default holds notifications back while another
    /// app is in front, which would leave the camera on.
    fn hear_of_locks(&self) {
        // SAFETY: the observer has that method, taking a notification, and outlives the app
        // (`watch`).
        unsafe {
            NSDistributedNotificationCenter::defaultCenter()
                .addObserver_selector_name_object_suspensionBehavior(
                    self,
                    sel!(screenLocked:),
                    Some(ns_string!("com.apple.screenIsLocked")),
                    None,
                    NSNotificationSuspensionBehavior::DeliverImmediately,
                );
        }
    }

    /// Hear of sleep and of another user taking the screen.
    fn hear_of_the_workspace(&self) {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: AppKit's own names, and as above.
        unsafe {
            for (heard, name) in [
                (sel!(asleep:), NSWorkspaceWillSleepNotification),
                (sel!(asleep:), NSWorkspaceScreensDidSleepNotification),
                (
                    sel!(switchedUser:),
                    NSWorkspaceSessionDidResignActiveNotification,
                ),
            ] {
                center.addObserver_selector_name_object(self, heard, Some(name), None);
            }
        }
    }
}

/// Call `tell` each time the screen locks, the Mac or its screens sleep or another user
/// takes the screen, on the main thread, while the app runs. Called on the main thread.
pub(super) fn watch(tell: impl Fn(PutAway) + 'static) {
    let observer = Observer::new(Box::new(tell));
    observer.hear_of_locks();
    observer.hear_of_the_workspace();
    // The centers don't keep their observers: this one lives as long as the app.
    std::mem::forget(observer);
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    type Told = Rc<RefCell<Vec<PutAway>>>;

    fn observer() -> (Retained<Observer>, Told) {
        let told = Told::default();
        let tells = told.clone();
        let observer = Observer::new(Box::new(move |away| tells.borrow_mut().push(away)));
        (observer, told)
    }

    /// Never posted for real: every app on this Mac would hear it.
    #[test]
    fn the_method_macos_calls_for_a_lock_passes_the_news_on() {
        let (observer, told) = observer();
        // SAFETY: a notification of no one's, made here and handed to the method.
        unsafe {
            let news = NSNotification::notificationWithName_object(ns_string!("test"), None);
            let _: () = msg_send![&observer, screenLocked: &*news];
        }
        assert_eq!(*told.borrow(), [PutAway::ScreenLocked]);
    }

    /// The workspace's own center reaches this process alone.
    #[test]
    fn sleep_and_another_user_taking_the_screen_are_heard() {
        let (observer, told) = observer();
        observer.hear_of_the_workspace();
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: AppKit's own names, posted as macOS does; and the observer, which goes
        // away here, is taken out before.
        unsafe {
            for name in [
                NSWorkspaceWillSleepNotification,
                NSWorkspaceScreensDidSleepNotification,
                NSWorkspaceSessionDidResignActiveNotification,
            ] {
                center.postNotificationName_object(name, None);
            }
            center.removeObserver(&observer);
        }
        assert_eq!(
            *told.borrow(),
            [PutAway::Asleep, PutAway::Asleep, PutAway::SwitchedUser]
        );
    }
}
