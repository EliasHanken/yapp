//! The picture of a game's own program, in a view of ours under what GPUI draws. macOS draws it
//! there by the number that program was given; not a pixel of it passes through YAPP.
//!
//! The layer that does it is private to Apple, so it's looked for first. An empty place says
//! nothing by itself, so games come here only on a macOS where somebody saw one ([`seen_on`]).

#![allow(unsafe_code)] // Calls into AppKit; each block says why it's sound.

use std::ptr::NonNull;

use gpui::{AnyElement, App, Hsla, IntoElement as _, NativeView, Window};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{MainThreadMarker, class, msg_send, sel};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
use objc2_foundation::NSProcessInfo;
use yapp_client_core::game_inside::{Held, PictureId, Press, seen_on};

use super::super::hands::Struck;

fn shows() -> Sel {
    sel!(setContextId:)
}

/// The class that shows another program's picture, if it's as we know it: one number goes in.
fn host() -> Option<&'static AnyClass> {
    let class = AnyClass::get(c"CALayerHost")?;
    let method = class.instance_method(shows())?;
    let number = method.argument_type(2)?;
    (method.arguments_count() == 3 && number.to_bytes() == b"I").then_some(class)
}

/// Whether a game may be inside YAPP here. Its own program looks at the system once more.
pub(in crate::games) fn can_be(_: &App) -> bool {
    let system = NSProcessInfo::processInfo().operatingSystemVersion();
    seen_on(system.majorVersion) && host().is_some()
}

/// The view, and whose picture is in it.
pub(super) struct Picture {
    native: NativeView,
    view: Retained<NSView>,
    shows: Option<PictureId>,
}

impl Picture {
    pub fn new(window: &mut Window, cx: &mut App) -> Option<Picture> {
        let view = NSView::new(MainThreadMarker::new()?);
        view.setWantsLayer(true);
        // Safety: plain calls on the main thread; a view that wants a layer has one. Nothing
        // that program draws is ever outside the place.
        unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![&view, layer];
            let _: () = msg_send![&*layer?, setMasksToBounds: true];
        }
        // Safety: a live view that is in no other.
        let native = unsafe { NativeView::new(NonNull::from(&*view).cast(), window, cx) };
        let native = native
            .inspect_err(|e| log::warn!("no place for a game's picture: {e:#}"))
            .ok()?;
        Some(Picture {
            native,
            view,
            shows: None,
        })
    }

    /// Show this one, in place of the last.
    pub fn show(&mut self, picture: Option<PictureId>) {
        if self.shows == picture {
            return;
        }
        self.shows = picture;
        let none: Option<&AnyObject> = None;
        // Safety: plain calls on the main thread; the private one was looked for, with what it
        // takes.
        unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![&self.view, layer];
            let Some(layer) = layer else { return };
            let _: () = msg_send![&layer, setSublayers: none];
            if let (Some(picture), Some(host)) = (picture, host()) {
                let shown: Retained<AnyObject> = msg_send![host, new];
                let _: () = msg_send![&shown, setContextId: picture.expose()];
                let _: () = msg_send![&layer, addSublayer: &*shown];
            }
        }
    }

    /// `behind`: seen for a moment where the picture isn't as large as its place yet.
    pub fn draw(&self, behind: Hsla, cx: &mut App) -> AnyElement {
        self.native.set_background(behind, cx);
        self.native.clone().into_any_element()
    }
}

/// The key GPUI is telling us of, which goes down (or is held) or comes `up`: it says what a
/// key means, and a game asks which it is.
pub(super) fn struck(up: bool) -> Option<Struck> {
    MainThreadMarker::new()?;
    // Safety: plain getters on the main thread.
    let event: Option<Retained<NSEvent>> = unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        msg_send![&app, currentEvent]
    };
    let event = event?;
    let press = match event.r#type() {
        NSEventType::KeyDown if event.isARepeat() => Press::Again,
        NSEventType::KeyDown => Press::Down,
        NSEventType::KeyUp => Press::Up,
        _ => return None,
    };
    if (press == Press::Up) != up {
        return None;
    }
    let text = |text: Option<_>| text.map(|text: Retained<_>| ToString::to_string(&*text));
    Some(Struck {
        press,
        text: text(event.characters()).unwrap_or_default(),
        plain: text(event.charactersIgnoringModifiers()).unwrap_or_default(),
        ..of(&event)
    })
}

/// The modifier it's telling us of.
pub(super) fn struck_modifier(_: gpui::Modifiers) -> Option<Struck> {
    MainThreadMarker::new()?;
    // Safety: plain getters on the main thread.
    let event: Option<Retained<NSEvent>> = unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        msg_send![&app, currentEvent]
    };
    // What it types is never asked for: AppKit ends the program for that.
    event
        .filter(|event| event.r#type() == NSEventType::FlagsChanged)
        .map(|event| of(&event))
}

/// Which key, and what's held with it.
fn of(event: &NSEvent) -> Struck {
    let flags = event.modifierFlags();
    let held = |flag| flags.contains(flag);
    Struck {
        press: Press::Down,
        code: event.keyCode(),
        text: String::new(),
        plain: String::new(),
        held: Held {
            shift: held(NSEventModifierFlags::Shift),
            control: held(NSEventModifierFlags::Control),
            option: held(NSEventModifierFlags::Option),
            caps_lock: held(NSEventModifierFlags::CapsLock),
        },
        command: held(NSEventModifierFlags::Command) || matches!(event.keyCode(), 54 | 55),
    }
}
