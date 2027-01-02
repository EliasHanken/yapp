//! What Windows says of its outputs. Opens none of them.
#![allow(unsafe_code)] // COM; each block says why it is sound.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_EnumeratorName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    IMMDeviceEnumerator, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};
use windows::core::{BSTR, HSTRING, Result};
use yapp_client_core::call::{AudioDevice, DeviceKind, PlaysOn};

use crate::capture::win_com::Com;
use crate::lost::default_for_calls;

/// Windows' list of devices, for one look.
pub(crate) struct Windows {
    all: IMMDeviceEnumerator,
    /// Left after `all` is let go.
    _com: Com,
}

impl Windows {
    /// `None` if Windows won't: nothing is known then.
    pub(crate) fn open() -> Option<Self> {
        let com = Com::enter();
        // SAFETY: the documented way to get one; COM is on this thread.
        let all = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) };
        match all {
            Ok(all) => Some(Windows { all, _com: com }),
            Err(e) => {
                tracing::warn!(error = %e, "Windows doesn't say which outputs are headphones");
                None
            }
        }
    }

    /// Marks the default among `devices`, which is the one for calls, as that's what a call
    /// opens, and what each output plays on.
    pub(crate) fn tell(&self, kind: DeviceKind, devices: &mut [AudioDevice]) {
        let default = default_for_calls(&self.all, kind).ok();
        for device in devices {
            let id = device.id.as_str();
            device.is_default = default.as_deref() == Some(id);
            if kind == DeviceKind::Output {
                device.plays_on = self.plays_on(id).unwrap_or_default();
            }
        }
    }

    fn plays_on(&self, id: &str) -> Result<PlaysOn> {
        // SAFETY: the documented calls; the name lives through the first.
        let said = unsafe {
            let device = self.all.GetDevice(&HSTRING::from(id))?;
            device.OpenPropertyStore(STGM_READ)?
        };
        let read = |key: &PROPERTYKEY| -> Result<PROPVARIANT> {
            // SAFETY: the documented call; the key lives through it.
            unsafe { said.GetValue(key) }
        };
        let form = u32::try_from(&read(&PKEY_AudioEndpoint_FormFactor)?)?;
        let bus = BSTR::try_from(&read(&PKEY_Device_EnumeratorName)?)?;
        Ok(super::comes_out(form, &bus.to_string()))
    }
}
