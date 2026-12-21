//! How a microphone or speakers is connected: whether it's Bluetooth (fast voice slice 3,
//! docs/plans/2026-12-20-fast-voice.md "Bluetooth warning"; client-core's `Bluetooth`
//! says what the app does with it).
//!
//! The system is asked by the id libwebrtc lists the device under ([`crate::devices`]):
//! - **macOS**: CoreAudio's transport type (`kAudioDevicePropertyTransportType`) for
//!   the device's `AudioObjectID`, the number libwebrtc lists it under. Bluetooth and
//!   Bluetooth LE count.
//! - **Windows**: the endpoint's enumerator (`DEVPKEY_Device_EnumeratorName`), from its
//!   property store; libwebrtc lists endpoints by their own id. `BTHENUM` (classic
//!   audio), `BTHHFENUM` (a headset's call mode) and the LE ones (`BTHLE…`) all begin
//!   with `BTH`. Compile-checked only; not tried on Windows.
//! - **Linux**: nothing to ask (no transport through ALSA or libwebrtc's PulseAudio
//!   lists), so never Bluetooth here; the 16 kHz signal covers the microphone.
//!
//! Asking never opens a device: it reads a property, as listing does.

/// What the system says connects a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Transport {
    /// macOS: CoreAudio's transport type, a four-character code.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    CoreAudio(u32),
    /// Windows: the name of the bus driver that enumerated the device.
    #[cfg_attr(not(windows), allow(dead_code))]
    Enumerator(String),
}

/// CoreAudio's `kAudioDeviceTransportTypeBluetooth` and `…BluetoothLE` (`'blue'`,
/// `'blea'`), spelled out so the rule is the same, and tested, everywhere.
const CORE_AUDIO_BLUETOOTH: [u32; 2] = [u32::from_be_bytes(*b"blue"), u32::from_be_bytes(*b"blea")];

impl Transport {
    pub(crate) fn is_bluetooth(&self) -> bool {
        match self {
            Transport::CoreAudio(code) => CORE_AUDIO_BLUETOOTH.contains(code),
            Transport::Enumerator(name) => name
                .get(..3)
                .is_some_and(|start| start.eq_ignore_ascii_case("BTH")),
        }
    }
}

/// Asks the system how devices are connected: the one place this touches the OS.
pub(crate) trait Transports {
    /// What connects the device libwebrtc lists as `id`, if the system says.
    fn transport(&self, id: &str) -> Option<Transport>;

    /// Whether the device libwebrtc lists as `id` is Bluetooth, as far as the system says.
    fn is_bluetooth(&self, id: &str) -> bool {
        self.transport(id).is_some_and(|t| t.is_bluetooth())
    }
}

/// This system's [`Transports`].
pub(crate) fn system() -> impl Transports {
    imp::System::new()
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // One CoreAudio property read; the block says why it is sound.
mod imp {
    use std::ffi::c_void;
    use std::ptr::NonNull;

    use objc2_core_audio::{
        AudioObjectGetPropertyData, AudioObjectPropertyAddress, kAudioDevicePropertyTransportType,
        kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
    };

    use super::{Transport, Transports};

    pub(super) struct System;

    impl System {
        pub(super) fn new() -> Self {
            System
        }
    }

    impl Transports for System {
        fn transport(&self, id: &str) -> Option<Transport> {
            // libwebrtc lists macOS devices under their AudioObjectID; its stand-in for
            // the default (`default`) isn't one.
            let device: u32 = id.parse().ok()?;
            let mut address = AudioObjectPropertyAddress {
                mSelector: kAudioDevicePropertyTransportType,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain,
            };
            let mut transport: u32 = 0;
            let mut size = size_of::<u32>() as u32;
            // SAFETY: the address and size point at live locals, and `transport` has room
            // for the `size` bytes CoreAudio may write (a UInt32, as the property is
            // documented). An id that isn't a device gets an error status, not a crash.
            let status = unsafe {
                AudioObjectGetPropertyData(
                    device,
                    NonNull::from(&mut address),
                    0,
                    std::ptr::null(),
                    NonNull::from(&mut size),
                    NonNull::from(&mut transport).cast::<c_void>(),
                )
            };
            (status == 0 && size as usize == size_of::<u32>())
                .then_some(Transport::CoreAudio(transport))
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // COM calls; each block says why it is sound.
mod imp {
    use std::cell::RefCell;

    use windows::Win32::Devices::Properties::DEVPKEY_Device_EnumeratorName;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        STGM_READ,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::core::HSTRING;

    use super::{Transport, Transports};

    thread_local! {
        /// This thread's device enumerator, made at its first listing and kept for the
        /// thread's life: a call lists every 2 s on the runtime's blocking threads,
        /// which are reused, so it isn't made anew each time.
        static ENUMERATOR: RefCell<Option<Enumerator>> = const { RefCell::new(None) };
    }

    /// COM, initialised on this thread for as long as this lives (if this did it).
    struct Com(bool);

    impl Com {
        fn init() -> Com {
            // SAFETY: plain COM set-up. A thread already in another apartment gets
            // RPC_E_CHANGED_MODE: COM is usable there, and not ours to uninitialise.
            Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: pairs the successful `CoInitializeEx` in `Com::init`, on the
                // same thread (this lives in a thread-local).
                unsafe { CoUninitialize() };
            }
        }
    }

    struct Enumerator {
        // Released before `_com`, as fields drop in order.
        devices: IMMDeviceEnumerator,
        _com: Com,
    }

    impl Enumerator {
        fn new() -> Option<Enumerator> {
            let com = Com::init();
            // SAFETY: creates the system's device enumerator; COM is initialised above.
            let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) };
            Some(Enumerator {
                devices: devices.ok()?,
                _com: com,
            })
        }

        fn transport(&self, id: &str) -> Option<Transport> {
            // SAFETY: COM calls on interfaces this thread holds; the key is a static
            // whose layout PROPERTYKEY shares (a GUID and a u32), as cpal reads it too.
            unsafe {
                let device = self.devices.GetDevice(&HSTRING::from(id)).ok()?;
                let store = device.OpenPropertyStore(STGM_READ).ok()?;
                let key = &DEVPKEY_Device_EnumeratorName as *const _ as *const PROPERTYKEY;
                let value = store.GetValue(key).ok()?;
                let inner = &value.Anonymous.Anonymous;
                if inner.vt != VT_LPWSTR {
                    return None;
                }
                let name = inner.Anonymous.pwszVal.to_string().ok()?;
                Some(Transport::Enumerator(name))
            }
        }
    }

    pub(super) struct System;

    impl System {
        pub(super) fn new() -> Self {
            System
        }
    }

    impl Transports for System {
        fn transport(&self, id: &str) -> Option<Transport> {
            ENUMERATOR.with_borrow_mut(|kept| {
                if kept.is_none() {
                    // Made again next time if it couldn't be.
                    *kept = Enumerator::new();
                }
                kept.as_ref()?.transport(id)
            })
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use super::{Transport, Transports};

    pub(super) struct System;

    impl System {
        pub(super) fn new() -> Self {
            System
        }
    }

    impl Transports for System {
        fn transport(&self, _id: &str) -> Option<Transport> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// A system that answers from a table.
    struct Fake(HashMap<&'static str, Transport>);

    impl Transports for Fake {
        fn transport(&self, id: &str) -> Option<Transport> {
            self.0.get(id).cloned()
        }
    }

    fn code(four: &[u8; 4]) -> Transport {
        Transport::CoreAudio(u32::from_be_bytes(*four))
    }

    #[test]
    fn coreaudio_bluetooth_and_bluetooth_le_count_and_nothing_else() {
        assert!(code(b"blue").is_bluetooth());
        assert!(code(b"blea").is_bluetooth());
        for other in [b"bltn", b"usb ", b"hdmi", b"virt", b"airp", b"grup"] {
            assert!(!code(other).is_bluetooth(), "{other:?}");
        }
    }

    #[test]
    fn the_codes_are_coreaudios() {
        #[cfg(target_os = "macos")]
        assert_eq!(
            CORE_AUDIO_BLUETOOTH,
            [
                objc2_core_audio::kAudioDeviceTransportTypeBluetooth,
                objc2_core_audio::kAudioDeviceTransportTypeBluetoothLE
            ]
        );
    }

    #[test]
    fn windows_bluetooth_enumerators_count_whatever_their_case() {
        for name in ["BTHENUM", "BTHHFENUM", "BTHLEDEVICE", "bthenum"] {
            assert!(Transport::Enumerator(name.into()).is_bluetooth(), "{name}");
        }
        for name in ["HDAUDIO", "USB", "MMDEVAPI", "SW", "BT", ""] {
            assert!(!Transport::Enumerator(name.into()).is_bluetooth(), "{name}");
        }
    }

    #[test]
    fn a_device_the_system_says_nothing_about_isnt_bluetooth() {
        let system = Fake(HashMap::from([
            ("74", code(b"blue")),
            ("80", code(b"bltn")),
        ]));
        assert!(system.is_bluetooth("74"));
        assert!(!system.is_bluetooth("80"));
        assert!(!system.is_bluetooth("default"), "the stand-in");
        assert!(!system.is_bluetooth("99"), "gone since listing");
    }

    #[test]
    fn asking_about_a_device_that_isnt_there_says_nothing() {
        // On macOS this asks CoreAudio for a property of an id that's no device: a
        // property read, which opens nothing.
        let system = system();
        assert_eq!(system.transport("not a number"), None);
        assert_eq!(system.transport("4294967295"), None);
    }
}
