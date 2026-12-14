//! Which microphone and speakers calls use (M2a slice 3b).
//!
//! You pick a device, or none to follow the system's default. The pick is kept per
//! device in the cache's preferences, by the engine's id and the device's name: ids can
//! change when a device is plugged in again or the computer restarts (macOS numbers
//! devices afresh), so a pick whose id is gone is found again by its name. A pick that
//! isn't there at all is stood in for by the system default, and used again as soon as
//! it's back; [`DeviceChoice::missing`] says so meanwhile.
//!
//! Lists come from the [`CallEngine`](super::CallEngine): when the app asks
//! ([`ClientHandle::refresh_audio_devices`]), when a call starts, and while a call is up
//! whenever the engine reports a change. Listing never opens a device.

use serde::{Deserialize, Serialize};

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;

/// A microphone or speakers, as the call engine names it. Opaque, and not forever: see
/// the module's notes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AudioDeviceId(String);

impl AudioDeviceId {
    pub fn new(id: impl Into<String>) -> Self {
        AudioDeviceId(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A microphone or speakers that is there now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: AudioDeviceId,
    /// What the system calls it, such as "MacBook Pro Microphone".
    pub name: String,
    /// The system's default now. Not every engine can tell on every system (LiveKit's
    /// can't on Windows); then none is.
    pub is_default: bool,
}

/// The microphones and speakers there are, as an engine lists them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDeviceLists {
    pub inputs: Vec<AudioDevice>,
    pub outputs: Vec<AudioDevice>,
}

/// The microphone and speakers a call should use; `None` follows the system default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceSelection {
    pub input: Option<AudioDeviceId>,
    pub output: Option<AudioDeviceId>,
}

/// A device you picked, as it was when you picked it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenDevice {
    pub id: AudioDeviceId,
    pub name: String,
}

/// Your pick for one kind of device, and what is used because of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceChoice {
    /// What you picked; `None` follows the system default.
    pub chosen: Option<ChosenDevice>,
    /// The device used now (calls use it from the start): the pick, possibly under a new
    /// id, or `None` for the system default.
    pub using: Option<AudioDeviceId>,
    /// Your pick isn't there now, so the system default stands in until it's back.
    pub missing: bool,
}

/// The microphones and speakers last seen, and your picks: what a settings page and the
/// voice bar show. Changes come with [`ClientEvent::AudioDevicesChanged`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDevices {
    /// Empty until listed: see [`ClientHandle::refresh_audio_devices`].
    pub inputs: Vec<AudioDevice>,
    pub outputs: Vec<AudioDevice>,
    pub input: DeviceChoice,
    pub output: DeviceChoice,
}

/// Microphones or speakers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Input,
    Output,
}

impl Kind {
    /// The preference that keeps the pick: a [`ChosenDevice`] as JSON, or empty for none.
    fn pref(self) -> &'static str {
        match self {
            Kind::Input => "voice.input_device",
            Kind::Output => "voice.output_device",
        }
    }

    fn of(self, lists: &AudioDeviceLists) -> &[AudioDevice] {
        match self {
            Kind::Input => &lists.inputs,
            Kind::Output => &lists.outputs,
        }
    }
}

/// What `chosen` comes to among the devices `present` (`None`: not listed yet).
fn resolve(chosen: Option<ChosenDevice>, present: Option<&[AudioDevice]>) -> DeviceChoice {
    let Some(pick) = &chosen else {
        return DeviceChoice::default();
    };
    // Not listed yet: trust the pick; the engine falls back if it's gone.
    let Some(present) = present else {
        return DeviceChoice {
            using: Some(pick.id.clone()),
            chosen,
            missing: false,
        };
    };
    let found = present.iter().find(|d| d.id == pick.id).or_else(|| {
        let named = |d: &&AudioDevice| !pick.name.is_empty() && d.name == pick.name;
        present.iter().find(named)
    });
    DeviceChoice {
        using: found.map(|d| d.id.clone()),
        missing: found.is_none(),
        chosen,
    }
}

impl ClientHandle {
    /// The microphones and speakers last seen, and your picks. Without a call engine,
    /// the lists stay empty.
    pub fn audio_devices(&self) -> AudioDevices {
        audio_devices(&self.shared)
    }

    /// List the microphones and speakers now (a settings page asks when it opens; a call
    /// keeps the list current by itself). Never opens them, so it asks for no
    /// permission. A list that can't be had counts as no devices.
    pub async fn refresh_audio_devices(&self) -> AudioDevices {
        if let Some(engine) = self.shared.calls.engine() {
            refresh(&self.shared, engine.as_ref()).await;
        }
        audio_devices(&self.shared)
    }

    /// Use `device` as the microphone from now on, switching a call that is up; `None`
    /// follows the system default. Kept on this device. `device` must be in the last
    /// list ([`ClientError::NotFound`] if it isn't).
    pub async fn set_input_device(
        &self,
        device: Option<&AudioDeviceId>,
    ) -> Result<(), ClientError> {
        self.choose(Kind::Input, device).await
    }

    /// Use `device` as the speakers from now on, switching a call that is up; `None`
    /// follows the system default. Kept on this device. `device` must be in the last
    /// list ([`ClientError::NotFound`] if it isn't).
    pub async fn set_output_device(
        &self,
        device: Option<&AudioDeviceId>,
    ) -> Result<(), ClientError> {
        self.choose(Kind::Output, device).await
    }

    async fn choose(&self, kind: Kind, device: Option<&AudioDeviceId>) -> Result<(), ClientError> {
        let sh = &self.shared;
        let stored = match device {
            None => String::new(),
            Some(id) => {
                let lists = sh.calls.device_lists().unwrap_or_default();
                let found = kind.of(&lists).iter().find(|d| &d.id == id);
                let device = found.ok_or(ClientError::NotFound)?;
                let chosen = ChosenDevice {
                    id: device.id.clone(),
                    name: device.name.clone(),
                };
                serde_json::to_string(&chosen).map_err(|e| ClientError::Corrupt(e.to_string()))?
            }
        };
        sh.cache.set_pref(kind.pref(), &stored).await?;
        // A call that is up switches when it hears this.
        let _ = sh.events.send(ClientEvent::AudioDevicesChanged);
        Ok(())
    }
}

pub(crate) fn audio_devices(sh: &Shared) -> AudioDevices {
    let lists = sh.calls.device_lists();
    let choice = |kind: Kind| resolve(chosen(sh, kind), lists.as_ref().map(|l| kind.of(l)));
    let (input, output) = (choice(Kind::Input), choice(Kind::Output));
    let lists = lists.unwrap_or_default();
    AudioDevices {
        inputs: lists.inputs,
        outputs: lists.outputs,
        input,
        output,
    }
}

/// The devices a call should use now.
pub(crate) fn selection(sh: &Shared) -> DeviceSelection {
    let devices = audio_devices(sh);
    DeviceSelection {
        input: devices.input.using,
        output: devices.output.using,
    }
}

/// Ask `engine` for the devices there are, and keep them.
pub(crate) async fn refresh(sh: &Shared, engine: &dyn super::CallEngine) {
    let lists = match engine.audio_devices().await {
        Ok(lists) => lists,
        Err(e) => {
            tracing::warn!(error = %e, "couldn't list the microphones and speakers");
            AudioDeviceLists::default()
        }
    };
    listed(sh, lists);
}

/// Keep `lists` as the devices there are, and say so if that's news.
pub(crate) fn listed(sh: &Shared, lists: AudioDeviceLists) {
    if sh.calls.set_device_lists(lists) {
        let _ = sh.events.send(ClientEvent::AudioDevicesChanged);
    }
}

/// Your pick of `kind`, as kept.
fn chosen(sh: &Shared, kind: Kind) -> Option<ChosenDevice> {
    let stored = sh.cache.pref(kind.pref()).ok().flatten()?;
    if stored.is_empty() {
        return None;
    }
    match serde_json::from_str(&stored) {
        Ok(chosen) => Some(chosen),
        Err(e) => {
            // Written by an older or newer app: follow the default until picked again.
            tracing::warn!(error = %e, pref = kind.pref(), "ignoring an unreadable device pick");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str) -> AudioDevice {
        AudioDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
            is_default: false,
        }
    }

    fn pick(id: &str, name: &str) -> Option<ChosenDevice> {
        Some(ChosenDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
        })
    }

    #[test]
    fn a_pick_is_found_by_its_id_then_by_its_name() {
        let present = [device("41", "USB Microphone"), device("7", "Built-in")];
        let by_id = resolve(pick("41", "Old name"), Some(&present));
        assert_eq!(by_id.using, Some(AudioDeviceId::new("41")));
        assert!(!by_id.missing);

        let replugged = resolve(pick("12", "USB Microphone"), Some(&present));
        assert_eq!(
            replugged.using,
            Some(AudioDeviceId::new("41")),
            "a new id, the same name"
        );
        assert!(!replugged.missing);
    }

    #[test]
    fn a_pick_thats_gone_leaves_the_default_and_says_so() {
        let present = [device("7", "Built-in")];
        let gone = resolve(pick("41", "USB Microphone"), Some(&present));
        assert_eq!(gone.using, None, "the system default");
        assert!(gone.missing);
        assert_eq!(gone.chosen, pick("41", "USB Microphone"), "kept");
    }

    #[test]
    fn a_nameless_pick_is_found_only_by_its_id() {
        let present = [device("7", "")];
        assert!(resolve(pick("41", ""), Some(&present)).missing);
    }

    #[test]
    fn no_pick_follows_the_default_and_an_unlisted_pick_is_trusted() {
        assert_eq!(resolve(None, Some(&[])), DeviceChoice::default());
        let unlisted = resolve(pick("41", "USB Microphone"), None);
        assert_eq!(unlisted.using, Some(AudioDeviceId::new("41")));
        assert!(!unlisted.missing);
    }
}
