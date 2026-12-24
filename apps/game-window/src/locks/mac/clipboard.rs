//! For the trial: a clipboard that isn't the person's.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2::sel;
use objc2_app_kit::NSPasteboard;
use objc2_foundation::NSString;

/// The trial must never read or write the person's clipboard. WebKit asks AppKit for it in this
/// process, so in the trial AppKit hands out a private one.
pub fn use_our_own() {
    extern "C-unwind" fn ours(_: &AnyClass, _: objc2::runtime::Sel) -> *mut NSPasteboard {
        Retained::autorelease_ptr(own_board())
    }
    extern "C-unwind" fn ours_named(
        _: &AnyClass,
        _: objc2::runtime::Sel,
        _name: *const NSString,
    ) -> *mut NSPasteboard {
        Retained::autorelease_ptr(own_board())
    }
    thread_local! {
        static BOARD: std::cell::OnceCell<Retained<NSPasteboard>> = const { std::cell::OnceCell::new() };
    }
    fn own_board() -> Retained<NSPasteboard> {
        BOARD.with(|b| {
            b.get_or_init(NSPasteboard::pasteboardWithUniqueName)
                .clone()
        })
    }
    let class = AnyClass::get(c"NSPasteboard").expect("AppKit").metaclass();
    // Make the board before its maker is replaced.
    own_board();
    // Safety: both replacements have the signature of the method they replace.
    unsafe {
        let general = class
            .instance_method(sel!(generalPasteboard))
            .expect("AppKit");
        general.set_implementation(std::mem::transmute::<
            extern "C-unwind" fn(&AnyClass, objc2::runtime::Sel) -> *mut NSPasteboard,
            objc2::runtime::Imp,
        >(ours));
        let named = class
            .instance_method(sel!(pasteboardWithName:))
            .expect("AppKit");
        named.set_implementation(std::mem::transmute::<
            extern "C-unwind" fn(
                &AnyClass,
                objc2::runtime::Sel,
                *const NSString,
            ) -> *mut NSPasteboard,
            objc2::runtime::Imp,
        >(ours_named));
    }
    let real = "Apple CFPasteboard general";
    let general = NSPasteboard::generalPasteboard().name().to_string();
    let named = NSPasteboard::pasteboardWithName(&NSString::from_str(real))
        .name()
        .to_string();
    assert!(
        general != real && named != real,
        "the real clipboard is in reach"
    );
}

/// What the trial's own clipboard holds.
pub fn text() -> String {
    let kind = NSString::from_str("public.utf8-plain-text");
    NSPasteboard::generalPasteboard()
        .stringForType(&kind)
        .map(|t| t.to_string())
        .unwrap_or_default()
}
