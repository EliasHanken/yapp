//! What Windows says of the devices, and libwebrtc's device module started again.
#![allow(unsafe_code)] // COM; each block says why it is sound.

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};

use livekit::prelude::PlatformAudio;
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::native::{capture_processing, playout_processing};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eCapture,
    eCommunications, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{HSTRING, PCWSTR, Result, implement};
use yapp_client_core::call::{CallError, CallEvents, DeviceKind};

use super::{Endpoint, Reviver};
use crate::capture::win_com::Com;
use crate::devices::{self, Switched};
use crate::playout::POLL;

/// How often each device has gone away, by its id.
type Gone = Arc<Mutex<HashMap<String, u64>>>;

/// The thread that looks; it ends once this is stopped or dropped.
pub(crate) struct Watching {
    stop: mpsc::Sender<()>,
}

impl Watching {
    /// Ends it, without waiting: a restart under way is finished first.
    pub(crate) fn stop(&self) {
        let _ = self.stop.send(());
    }
}

/// Looks every [`POLL`] while the call lasts, and reports on `events`. `platform` keeps the
/// device module open until a restart under way is done, as in `playout`. `None` if there
/// can be no thread: the call is as good as without.
pub(crate) fn watch(platform: PlatformAudio, events: CallEvents) -> Option<Watching> {
    let (stop, stopped) = mpsc::channel::<()>();
    let looking = move || {
        let _com = Com::enter();
        let _open = platform;
        let devices = match Devices::open() {
            Ok(devices) => devices,
            Err(e) => {
                tracing::warn!(error = %e, "a device that goes away won't be started again");
                return;
            }
        };
        let of = |kind| {
            let devices = &devices;
            Reviver::new(kind, OnWindows { kind, devices })
        };
        let mut revivers = [of(DeviceKind::Input), of(DeviceKind::Output)];
        while stopped.recv_timeout(POLL) == Err(RecvTimeoutError::Timeout) {
            for reviver in &mut revivers {
                if let Some(event) = reviver.look() {
                    events.send(event);
                }
            }
        }
    };
    let thread = std::thread::Builder::new().name("yapp-lost-devices".into());
    match thread.spawn(looking) {
        Ok(_) => Some(Watching { stop }),
        Err(e) => {
            tracing::warn!(error = %e, "a device that goes away won't be started again");
            None
        }
    }
}

/// Windows' devices, and what it says of them while this lives.
struct Devices {
    all: IMMDeviceEnumerator,
    told: IMMNotificationClient,
    gone: Gone,
}

impl Devices {
    fn open() -> Result<Self> {
        // SAFETY: the documented way to get one; COM is on this thread (`watch`).
        let all: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let gone = Gone::default();
        let told: IMMNotificationClient = Told(gone.clone()).into();
        // SAFETY: `told` is kept until it is unregistered, when this is dropped.
        unsafe { all.RegisterEndpointNotificationCallback(&told)? };
        Ok(Devices { all, told, gone })
    }

    fn is_there(&self, id: &str) -> bool {
        // SAFETY: the documented calls; the name lives through the first.
        let state = unsafe {
            (self.all.GetDevice(&HSTRING::from(id))).and_then(|device| device.GetState())
        };
        state.is_ok_and(|state| state == DEVICE_STATE_ACTIVE)
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: registered by `open`, on this enumerator.
        let _ = unsafe { (self.all).UnregisterEndpointNotificationCallback(&self.told) };
    }
}

/// The default for calls: what libwebrtc opens while nothing is picked.
pub(crate) fn default_for_calls(all: &IMMDeviceEnumerator, kind: DeviceKind) -> Result<String> {
    let flow = match kind {
        DeviceKind::Input => eCapture,
        DeviceKind::Output => eRender,
    };
    // SAFETY: the documented call, on an enumerator the caller holds.
    id_of(&unsafe { all.GetDefaultAudioEndpoint(flow, eCommunications)? })
}

fn id_of(device: &IMMDevice) -> Result<String> {
    // SAFETY: Windows gives a string that ends in a zero, ours to free, which is done once
    // it's copied.
    unsafe {
        let id = device.GetId()?;
        let copy = String::from_utf16_lossy(id.as_wide());
        CoTaskMemFree(Some(id.0.cast_const().cast()));
        Ok(copy)
    }
}

/// Counts the devices that go. Windows calls it on a thread of its own, and it mustn't wait
/// there: the lock is held for a moment only, here and by the one who reads.
#[implement(IMMNotificationClient)]
struct Told(Gone);

impl Told_Impl {
    fn went(&self, id: &PCWSTR) {
        if id.is_null() {
            return;
        }
        // SAFETY: Windows' own string, there for the length of its call to us.
        let id = String::from_utf16_lossy(unsafe { id.as_wide() });
        let mut gone = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *gone.entry(id).or_default() += 1;
    }
}

impl IMMNotificationClient_Impl for Told_Impl {
    fn OnDeviceStateChanged(&self, id: &PCWSTR, state: DEVICE_STATE) -> Result<()> {
        if state != DEVICE_STATE_ACTIVE {
            self.went(id);
        }
        Ok(())
    }

    fn OnDeviceRemoved(&self, id: &PCWSTR) -> Result<()> {
        self.went(id);
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

struct OnWindows<'a> {
    kind: DeviceKind,
    devices: &'a Devices,
}

impl Endpoint for OnWindows<'_> {
    fn wanted(&mut self) -> Option<String> {
        match devices::picked(self.kind) {
            Some(id) => self.devices.is_there(&id).then_some(id),
            None => default_for_calls(&self.devices.all, self.kind).ok(),
        }
    }

    fn times_gone(&mut self, id: &str) -> u64 {
        let gone = (self.devices.gone.lock()).unwrap_or_else(PoisonError::into_inner);
        gone.get(id).copied().unwrap_or_default()
    }

    fn runs(&mut self) -> bool {
        devices::runs(self.kind)
    }

    fn meant(&mut self) -> bool {
        devices::meant(self.kind)
    }

    fn through(&mut self) -> u64 {
        match self.kind {
            DeviceKind::Input => capture_processing::frames_captured(),
            DeviceKind::Output => playout_processing::frames_mixed(),
        }
    }

    fn switched(&mut self) -> Option<Switched> {
        devices::switched(self.kind)
    }

    fn restart(&mut self) -> std::result::Result<(), CallError> {
        let (alone, what) = match self.kind {
            DeviceKind::Input => (&devices::CAPTURE, "microphone"),
            DeviceKind::Output => (&devices::PLAYOUT, "speakers"),
        };
        let _alone = alone.lock().unwrap_or_else(PoisonError::into_inner);
        let step = |done: bool, step: &str| {
            done.then_some(()).ok_or_else(|| {
                CallError::Devices(format!(
                    "the {what} went away, changed or stopped, and didn't start again ({step} failed)"
                ))
            })
        };
        let runtime = LkRuntime::instance();
        let factory = runtime.pc_factory();
        let picked = devices::picked(self.kind);
        // As in `playout`: libwebrtc may start it by itself after our stop. Then setting
        // the device and setting up say no, and it's on what there is now all the same.
        match self.kind {
            DeviceKind::Input => {
                step(factory.stop_recording(), "stop_recording")?;
                let set = match &picked {
                    Some(id) => factory.set_recording_device_by_guid(id),
                    None => factory.set_recording_device_to_default(),
                };
                step(set || devices::runs(self.kind), "set_recording_device")?;
                step(
                    factory.init_recording() || factory.recording_is_initialized(),
                    "init_recording",
                )?;
                step(factory.start_recording(), "start_recording")
            }
            DeviceKind::Output => {
                step(factory.stop_playout(), "stop_playout")?;
                let set = match &picked {
                    Some(id) => factory.set_playout_device_by_guid(id),
                    None => factory.set_playout_device_to_default(),
                };
                step(set || devices::runs(self.kind), "set_playout_device")?;
                step(
                    factory.init_playout() || factory.playout_is_initialized(),
                    "init_playout",
                )?;
                step(factory.start_playout(), "start_playout")
            }
        }
    }
}
