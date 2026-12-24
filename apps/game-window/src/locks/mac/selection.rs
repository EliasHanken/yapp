//! What a person can do with a page's text and pictures by the system's own means: the menu
//! under the right button (Search, Share, Translate), Services, Look Up, and dragging them out.
//! Each hands something the page chose to another program, past every wall. A game needs none
//! of them; its own menus and dragging inside its page work as before.
//!
//! The web view asks itself about each, so its class gets answers of ours. wry made that class
//! for the one web view in this program; a class of our own below it would break the system's
//! own watching of the view.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use std::mem::transmute;

use objc2::ffi::{NSInteger, class_addMethod, method_getTypeEncoding};
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{ClassType, class, msg_send, sel};
use objc2_web_kit::WKWebView;

/// Where a dragged thing may go: `NSDraggingContext`, and nowhere as `NSDragOperation`.
pub const OUTSIDE: NSInteger = 0;
pub const NOWHERE: usize = 0;

type Any = *mut AnyObject;

/// An empty menu never opens. The menu itself is refused before this, by a method that isn't
/// public; this one is, so it stands if that's ever gone.
extern "C-unwind" fn will_open_menu(_: &AnyObject, _: Sel, menu: Any, _event: Any) {
    // Safety: AppKit passes a menu, or nothing, which does nothing.
    unsafe { msg_send![menu, removeAllItems] }
}

/// Services ask here for what is selected.
extern "C-unwind" fn requestor(_: &AnyObject, _: Sel, _send: Any, _return: Any) -> Any {
    std::ptr::null_mut()
}

extern "C-unwind" fn quick_look(_: &AnyObject, _: Sel, _event: Any) {}

/// A press with force: the null object says "nothing at all", and nothing would say "as usual".
extern "C-unwind" fn force_press(
    _: &AnyObject,
    _: Sel,
    _what: Any,
    _kind: NSInteger,
    _data: Any,
) -> Any {
    // Safety: there is one, and it lives for ever.
    unsafe { msg_send![class!(NSNull), null] }
}

extern "C-unwind" fn drag(this: &AnyObject, _: Sel, session: Any, context: NSInteger) -> usize {
    if context == OUTSIDE {
        return NOWHERE;
    }
    // Safety: the web view's own answer, for dragging inside its page.
    unsafe {
        msg_send![super(this, WKWebView::class()), draggingSession: session, sourceOperationMaskForDraggingContext: context]
    }
}

/// Make `view` answer no.
pub fn lock(view: &WKWebView) -> Result<(), String> {
    // Safety: each has the arguments and the answer of the method it takes the place of. An
    // `extern "C-unwind"` function is what a method is.
    unsafe {
        let answers: [(Sel, Imp); 5] = [
            (
                sel!(willOpenMenu:withEvent:),
                transmute::<extern "C-unwind" fn(&AnyObject, Sel, Any, Any), Imp>(will_open_menu),
            ),
            (
                sel!(validRequestorForSendType:returnType:),
                transmute::<extern "C-unwind" fn(&AnyObject, Sel, Any, Any) -> Any, Imp>(requestor),
            ),
            (
                sel!(quickLookWithEvent:),
                transmute::<extern "C-unwind" fn(&AnyObject, Sel, Any), Imp>(quick_look),
            ),
            (
                sel!(_immediateActionAnimationControllerForHitTestResult:withType:userData:),
                transmute::<extern "C-unwind" fn(&AnyObject, Sel, Any, NSInteger, Any) -> Any, Imp>(
                    force_press,
                ),
            ),
            (
                sel!(draggingSession:sourceOperationMaskForDraggingContext:),
                transmute::<extern "C-unwind" fn(&AnyObject, Sel, Any, NSInteger) -> usize, Imp>(
                    drag,
                ),
            ),
        ];
        // The class it says it is: the system may have put one of its own in between.
        let class: &AnyClass = msg_send![view, class];
        for (method, answer) in answers {
            let usual = WKWebView::class().instance_method(method);
            let usual = usual.ok_or_else(|| format!("this macOS has no {method}"))?;
            let kinds = method_getTypeEncoding(usual);
            let class = std::ptr::from_ref(class).cast_mut();
            if !class_addMethod(class, method, answer, kinds).as_bool() {
                return Err(format!("{method} is somebody else's"));
            }
        }
    }
    Ok(())
}
