//! Carbon's hot keys: old, but still what macOS has for one combination without a
//! permission (an event tap, which sees every key, needs one). Declared here, since no
//! crate in the tree has them.
#![allow(unsafe_code)] // Carbon's C functions; each block says why it's sound.
#![allow(non_upper_case_globals)] // Named as Apple's headers name them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_core_foundation::{CFData, CFRetained, CFString};

use crate::{Combination, GlobalKeys, Layout, Modifiers, Pressed, RegisterError, Registered};

type OSStatus = i32;
type EventRef = *mut c_void;
type EventTargetRef = *mut c_void;
type EventHotKeyRef = *mut c_void;
type EventHandler = extern "C" fn(*mut c_void, EventRef, *mut c_void) -> OSStatus;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

const noErr: OSStatus = 0;
/// Not ours: let the next handler have it.
const eventNotHandledErr: OSStatus = -9874;
const eventHotKeyExistsErr: OSStatus = -9878;
const kEventClassKeyboard: u32 = u32::from_be_bytes(*b"keyb");
const kEventHotKeyPressed: u32 = 5;
const kEventParamDirectObject: u32 = u32::from_be_bytes(*b"----");
const typeEventHotKeyID: u32 = u32::from_be_bytes(*b"hkid");
/// Whose hot keys they are.
const SIGNATURE: u32 = u32::from_be_bytes(*b"yapp");

const cmdKey: u32 = 1 << 8;
const shiftKey: u32 = 1 << 9;
const optionKey: u32 = 1 << 11;
const controlKey: u32 = 1 << 12;

const kUCKeyActionDisplay: u16 = 3;
const kUCKeyTranslateNoDeadKeysMask: u32 = 1;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandler,
        count: usize,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        installed: *mut *mut c_void,
    ) -> OSStatus;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: EventTargetRef,
        options: u32,
        registered: *mut EventHotKeyRef,
    ) -> OSStatus;
    fn UnregisterEventHotKey(registered: EventHotKeyRef) -> OSStatus;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        wanted: u32,
        actual: *mut u32,
        size: usize,
        actual_size: *mut usize,
        out: *mut c_void,
    ) -> OSStatus;

    static kTISPropertyUnicodeKeyLayoutData: &'static CFString;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *mut c_void;
    fn TISGetInputSourceProperty(source: *mut c_void, key: &CFString) -> *const CFData;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const c_void,
        key_code: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead_keys: *mut u32,
        room: usize,
        length: *mut usize,
        out: *mut u16,
    ) -> OSStatus;
    fn CFRelease(object: *const c_void);
}

thread_local! {
    /// What to call for each hot key taken, by its id.
    static PRESSED: RefCell<HashMap<u32, Pressed>> = RefCell::default();
    /// The last id given, and whether our handler is installed.
    static LAST: RefCell<(u32, bool)> = const { RefCell::new((0, false)) };
}

/// macOS's hot keys, on the main thread.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HotKeys;

impl GlobalKeys for HotKeys {
    fn register(
        &self,
        combination: &Combination,
        pressed: Pressed,
    ) -> Result<Registered, RegisterError> {
        let place = (self.layout().place_of(combination)).ok_or(RegisterError::NoSuchKey)?;
        listen()?;
        let id = LAST.with_borrow_mut(|last| {
            last.0 += 1;
            last.0
        });
        let mut registered: EventHotKeyRef = std::ptr::null_mut();
        // SAFETY: plain values, and a pointer to write the new hot key to; on the main
        // thread, whose event loop GPUI runs.
        let status = unsafe {
            RegisterEventHotKey(
                u32::from(place),
                carbon(combination.modifiers),
                EventHotKeyID {
                    signature: SIGNATURE,
                    id,
                },
                GetApplicationEventTarget(),
                0,
                &mut registered,
            )
        };
        match (status, NonNull::new(registered)) {
            (noErr, Some(key)) => {
                PRESSED.with_borrow_mut(|all| all.insert(id, pressed));
                Ok(Registered::new(HotKey { key, id }))
            }
            (eventHotKeyExistsErr, _) => Err(RegisterError::Taken),
            (status, _) => Err(RegisterError::Failed(format!("macOS error {status}"))),
        }
    }

    fn layout(&self) -> Layout {
        // The person's own layout, or for one without Latin letters (Russian, Greek)
        // the Latin one macOS uses for shortcuts.
        [
            // SAFETY: both take nothing and return a retained source, or null.
            unsafe { TISCopyCurrentKeyboardLayoutInputSource() },
            // SAFETY: as above.
            unsafe { TISCopyCurrentASCIICapableKeyboardLayoutInputSource() },
        ]
        .map(layout_of)
        .into_iter()
        .flatten()
        .find(|layout| layout.place("a").is_some())
        .unwrap_or_else(Layout::us)
    }
}

/// A hot key taken; dropped, it's given back.
struct HotKey {
    key: NonNull<c_void>,
    id: u32,
}

impl Drop for HotKey {
    fn drop(&mut self) {
        PRESSED.with_borrow_mut(|all| all.remove(&self.id));
        // SAFETY: registered by us and not unregistered before; a raw pointer keeps this
        // on the thread it came from.
        unsafe { UnregisterEventHotKey(self.key.as_ptr()) };
    }
}

fn carbon(m: Modifiers) -> u32 {
    [
        (m.command, cmdKey),
        (m.shift, shiftKey),
        (m.alt, optionKey),
        (m.control, controlKey),
    ]
    .into_iter()
    .filter(|(held, _)| *held)
    .map(|(_, flag)| flag)
    .sum()
}

/// Put our handler in place, once.
fn listen() -> Result<(), RegisterError> {
    if LAST.with_borrow(|last| last.1) {
        return Ok(());
    }
    let pressed = EventTypeSpec {
        class: kEventClassKeyboard,
        kind: kEventHotKeyPressed,
    };
    // SAFETY: a handler that lives as long as the program, and one event type, copied.
    let status = unsafe {
        InstallEventHandler(
            GetApplicationEventTarget(),
            on_hot_key,
            1,
            &pressed,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if status != noErr {
        return Err(RegisterError::Failed(format!("macOS error {status}")));
    }
    LAST.with_borrow_mut(|last| last.1 = true);
    Ok(())
}

extern "C" fn on_hot_key(_: *mut c_void, event: EventRef, _: *mut c_void) -> OSStatus {
    let mut id = EventHotKeyID {
        signature: 0,
        id: 0,
    };
    // SAFETY: the event macOS called us with, and room for exactly the value asked for.
    let status = unsafe {
        GetEventParameter(
            event,
            kEventParamDirectObject,
            typeEventHotKeyID,
            std::ptr::null_mut(),
            size_of::<EventHotKeyID>(),
            std::ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status != noErr || id.signature != SIGNATURE {
        return eventNotHandledErr;
    }
    // Out of the map before calling: it may give the key back.
    let pressed = PRESSED.with_borrow(|all| all.get(&id.id).cloned());
    match pressed {
        Some(pressed) => {
            pressed();
            noErr
        }
        None => eventNotHandledErr,
    }
}

/// What `source`'s keys type; `None` for a null one, or one without a layout of its own.
fn layout_of(source: *mut c_void) -> Option<Layout> {
    let source = Source(NonNull::new(source)?);
    // SAFETY: a live input source and a constant key; the answer is the source's own (not
    // ours to release), so it's retained while we read it.
    let data = unsafe {
        let data = TISGetInputSourceProperty(source.0.as_ptr(), kTISPropertyUnicodeKeyLayoutData);
        CFRetained::retain(NonNull::new(data.cast_mut())?)
    };
    // SAFETY: takes nothing.
    let keyboard = u32::from(unsafe { LMGetKbdType() });
    // Every place with a character on it, the number pad left out.
    Some(Layout::from_keys(0..=50, |place, shift| {
        let mut dead_keys = 0;
        let mut out = [0_u16; 4];
        let mut length = 0;
        // Modifiers as UCKeyTranslate wants them: Carbon's, shifted down a byte.
        let modifiers = if shift { shiftKey >> 8 } else { 0 };
        // SAFETY: `data` holds the layout for the whole call, and `out` has the room it
        // says.
        let status = unsafe {
            UCKeyTranslate(
                CFData::byte_ptr(&data).cast(),
                place,
                kUCKeyActionDisplay,
                modifiers,
                keyboard,
                kUCKeyTranslateNoDeadKeysMask,
                &mut dead_keys,
                out.len(),
                &mut length,
                out.as_mut_ptr(),
            )
        };
        (status == noErr)
            .then(|| String::from_utf16(out.get(..length)?).ok())
            .flatten()
    }))
}

/// An input source we were given to release.
struct Source(NonNull<c_void>);

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: retained for us by the `Copy` function it came from, released once.
        unsafe { CFRelease(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // No test registers a hot key or asks for the layout (which wants the main thread):
    // docs/plans/2026-12-22-quick-capture.md lists what is checked by hand.

    #[test]
    fn modifiers_become_carbons_flags() {
        let all = Modifiers {
            command: true,
            control: true,
            alt: true,
            shift: true,
        };
        assert_eq!(carbon(all), 0x1b00);
        assert_eq!(carbon(Modifiers::default()), 0);
        let suggested: Combination = "cmd-shift-2".parse().unwrap();
        assert_eq!(carbon(suggested.modifiers), 0x0300);
    }
}
