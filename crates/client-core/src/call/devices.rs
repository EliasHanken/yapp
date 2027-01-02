//! Which microphone and speakers calls use (M2a slice 3b).
//!
//! You pick a device, or none to follow the system's default. The pick is kept per
//! device in the cache's preferences, by the engine's id and the device's name. Ids
//! aren't forever: macOS numbers devices afresh when they're plugged in again or the
//! computer restarts, and Linux numbers them by position, so another device can take a
//! pick's id. [`find_device`] is the one rule for finding a pick again (id with name,
//! then name). A pick that isn't there is stood in for by the system default, and used
//! again as soon as it's back; [`DeviceChoice::missing`] says so meanwhile.
//!
//! A call switches one device at a time, without holding up mute and the like. A
//! switch that fails leaves the call on the device it had, says why
//! ([`DeviceChoice::switch_failed`]), and isn't tried again until what the call should
//! use changes.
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
    /// The system's default now. Not every engine can tell on every system; then none is.
    pub is_default: bool,
    pub connection: DeviceConnection,
    /// Where its sound comes out. Of a microphone, not known.
    pub plays_on: PlaysOn,
}

/// Where the sound of an output comes out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlaysOn {
    Headphones,
    Speakers,
    /// The system doesn't say, or can be wrong about it, as with Bluetooth.
    #[default]
    NotKnown,
}

/// How a microphone or speakers are connected to this computer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeviceConnection {
    /// Part of the computer itself.
    BuiltIn,
    Bluetooth,
    /// In another way, or the engine can't tell (LiveKit's can on macOS only).
    #[default]
    Other,
}

/// The microphones and speakers there are, as an engine lists them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDeviceLists {
    pub inputs: Vec<AudioDevice>,
    pub outputs: Vec<AudioDevice>,
}

/// The microphone and speakers a call should use; `None` follows the system default.
/// Each is the device as client-core last saw it listed: an engine finds it again in its
/// own list with [`find_device`], as ids can move between listing and switching.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceSelection {
    pub input: Option<ChosenDevice>,
    pub output: Option<ChosenDevice>,
}

impl DeviceSelection {
    pub fn of(&self, kind: DeviceKind) -> Option<&ChosenDevice> {
        match kind {
            DeviceKind::Input => self.input.as_ref(),
            DeviceKind::Output => self.output.as_ref(),
        }
    }

    pub fn set(&mut self, kind: DeviceKind, device: Option<ChosenDevice>) {
        match kind {
            DeviceKind::Input => self.input = device,
            DeviceKind::Output => self.output = device,
        }
    }
}

/// A device you picked (as it was when you picked it), or one a call should use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenDevice {
    pub id: AudioDeviceId,
    pub name: String,
}

/// Where `device` is among the devices `present`, if it's there.
///
/// The one rule for finding a device again, used by client-core and by engines. Ids
/// can be reused (Linux numbers devices by position; macOS renumbers them), so the id
/// counts only with the name: the same id and name first, then the same name under any
/// id (a device plugged in again), then the id alone only for a device kept without a
/// name.
pub fn find_device<'a>(
    device: &ChosenDevice,
    present: &'a [AudioDevice],
) -> Option<&'a AudioDevice> {
    if device.name.is_empty() {
        return present.iter().find(|d| d.id == device.id);
    }
    let same = |d: &&AudioDevice| d.id == device.id && d.name == device.name;
    present
        .iter()
        .find(same)
        .or_else(|| present.iter().find(|d| d.name == device.name))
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
    /// The call couldn't move to `using`, and stays on the device it had: why, in words
    /// the app can show. Cleared when a later switch works or the call ends. One case is
    /// known ahead: with LiveKit on Windows, going back to the system default after
    /// picking a device takes a restart of the app ([`super::CallError::RestartNeeded`]).
    pub switch_failed: Option<String>,
    /// The engine had to restart the device by itself (its format changed under the
    /// call) and couldn't, so nothing is heard or sent on it: why, in words the app can
    /// show ([`super::CallEvent::DeviceRestarted`]). The engine keeps trying; cleared
    /// when it could, or the call ends. Apart from `switch_failed`: a switch that works
    /// doesn't mean the device runs again, and a restart that works doesn't make a
    /// failed switch good.
    pub restart_failed: Option<String>,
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

/// A Bluetooth headset that sounds worse than it can: see [`AudioDevices::dulled_headset`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DulledHeadset<'a> {
    pub headset: &'a AudioDevice,
    /// The computer's own microphone, if it has one: with that, the headset sounds as it
    /// should again.
    pub instead: Option<&'a AudioDevice>,
}

impl AudioDevices {
    /// Where the sound of a call comes out now. Not known either while a call couldn't move to
    /// the output it should be on.
    pub fn plays_on(&self) -> PlaysOn {
        if self.output.switch_failed.is_some() {
            return PlaysOn::NotKnown;
        }
        in_use(&self.outputs, &self.output).map_or_else(PlaysOn::default, |d| d.plays_on)
    }

    /// The Bluetooth headset you both hear through and talk into, if you do. While its
    /// microphone is open it plays in mono, and duller: Bluetooth hasn't room for more.
    pub fn dulled_headset(&self) -> Option<DulledHeadset<'_>> {
        let [microphone, headset] = [
            in_use(&self.inputs, &self.input)?,
            in_use(&self.outputs, &self.output)?,
        ];
        let bluetooth = |d: &AudioDevice| d.connection == DeviceConnection::Bluetooth;
        // The system lists the two halves of a headset apart, under one name.
        let is_one = microphone.name == headset.name;
        (bluetooth(microphone) && bluetooth(headset) && is_one).then(|| DulledHeadset {
            headset,
            instead: (self.inputs.iter()).find(|d| d.connection == DeviceConnection::BuiltIn),
        })
    }
}

/// The device of `present` that `choice` comes down to: its own, or the system default.
fn in_use<'a>(present: &'a [AudioDevice], choice: &DeviceChoice) -> Option<&'a AudioDevice> {
    present.iter().find(|d| match &choice.using {
        Some(id) => d.id == *id,
        None => d.is_default,
    })
}

/// Microphones or speakers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Input,
    Output,
}

impl DeviceKind {
    /// The preference that keeps the pick: a [`ChosenDevice`] as JSON, or empty for none.
    fn pref(self) -> &'static str {
        match self {
            DeviceKind::Input => "voice.input_device",
            DeviceKind::Output => "voice.output_device",
        }
    }

    fn of(self, lists: &AudioDeviceLists) -> &[AudioDevice] {
        match self {
            DeviceKind::Input => &lists.inputs,
            DeviceKind::Output => &lists.outputs,
        }
    }
}

/// The device to use for the pick `chosen` among the devices `present` (`None`: not
/// listed yet), and whether the pick is missing.
fn resolve(
    chosen: Option<&ChosenDevice>,
    present: Option<&[AudioDevice]>,
) -> (Option<ChosenDevice>, bool) {
    let Some(pick) = chosen else {
        return (None, false);
    };
    // Not listed yet: trust the pick; the engine falls back if it's gone.
    let Some(present) = present else {
        return (Some(pick.clone()), false);
    };
    match find_device(pick, present) {
        Some(found) => (
            Some(ChosenDevice {
                id: found.id.clone(),
                name: found.name.clone(),
            }),
            false,
        ),
        None => (None, true),
    }
}

impl ClientHandle {
    /// The microphones and speakers last seen, and your picks. Without a call engine,
    /// the lists stay empty.
    pub fn audio_devices(&self) -> AudioDevices {
        audio_devices(&self.shared)
    }

    /// Whether there are microphones and speakers to choose between: some were listed, or
    /// none have been yet by an app that can.
    pub fn has_audio_devices(&self) -> bool {
        match self.shared.calls.device_lists() {
            Some(lists) => !lists.inputs.is_empty() || !lists.outputs.is_empty(),
            None => self.shared.calls.engine().is_some(),
        }
    }

    /// List the microphones and speakers now (a settings page asks when it opens; a call
    /// keeps the list current by itself). Never opens them, so it asks for no
    /// permission. When listing fails, the last list stands.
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
        self.choose(DeviceKind::Input, device).await
    }

    /// Use `device` as the speakers from now on, switching a call that is up; `None`
    /// follows the system default. Kept on this device. `device` must be in the last
    /// list ([`ClientError::NotFound`] if it isn't).
    pub async fn set_output_device(
        &self,
        device: Option<&AudioDeviceId>,
    ) -> Result<(), ClientError> {
        self.choose(DeviceKind::Output, device).await
    }

    async fn choose(
        &self,
        kind: DeviceKind,
        device: Option<&AudioDeviceId>,
    ) -> Result<(), ClientError> {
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
    let choice = |kind: DeviceKind| {
        let chosen = chosen(sh, kind);
        let (using, missing) = resolve(chosen.as_ref(), lists.as_ref().map(|l| kind.of(l)));
        DeviceChoice {
            chosen,
            using: using.map(|d| d.id),
            missing,
            switch_failed: sh.calls.switch_failed(kind),
            restart_failed: sh.calls.restart_failed(kind),
        }
    };
    let (input, output) = (choice(DeviceKind::Input), choice(DeviceKind::Output));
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
    let lists = sh.calls.device_lists();
    let target = |kind: DeviceKind| {
        let chosen = chosen(sh, kind);
        resolve(chosen.as_ref(), lists.as_ref().map(|l| kind.of(l))).0
    };
    DeviceSelection {
        input: target(DeviceKind::Input),
        output: target(DeviceKind::Output),
    }
}

/// Ask `engine` for the devices there are, and keep them. A failed listing keeps the
/// last list: taking it for "no devices" would call every pick missing and switch a
/// call to the defaults until the next listing.
pub(crate) async fn refresh(sh: &Shared, engine: &dyn super::CallEngine) {
    match engine.audio_devices().await {
        Ok(lists) => listed(sh, lists),
        Err(e) => tracing::warn!(error = %e, "couldn't list the microphones and speakers"),
    }
}

/// Keep `lists` as the devices there are, and say so if that's news.
pub(crate) fn listed(sh: &Shared, lists: AudioDeviceLists) {
    if sh.calls.set_device_lists(lists) {
        let _ = sh.events.send(ClientEvent::AudioDevicesChanged);
    }
}

/// Your pick of `kind`, as kept.
fn chosen(sh: &Shared, kind: DeviceKind) -> Option<ChosenDevice> {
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
            connection: DeviceConnection::Other,
            plays_on: PlaysOn::NotKnown,
        }
    }

    /// A laptop's own microphone and speakers, and a headset whose two halves are
    /// `connection`: the default for both, unless picked otherwise.
    fn with_a_headset(connection: DeviceConnection) -> AudioDevices {
        let built_in = |id: &str, name: &str| AudioDevice {
            connection: DeviceConnection::BuiltIn,
            ..device(id, name)
        };
        let headset = |id: &str| AudioDevice {
            is_default: true,
            connection,
            ..device(id, "Headset")
        };
        AudioDevices {
            inputs: vec![built_in("1", "Laptop Microphone"), headset("2")],
            outputs: vec![built_in("3", "Laptop Speakers"), headset("4")],
            ..AudioDevices::default()
        }
    }

    fn picked(id: &str) -> DeviceChoice {
        DeviceChoice {
            using: Some(AudioDeviceId::new(id)),
            ..DeviceChoice::default()
        }
    }

    #[test]
    fn a_bluetooth_headset_for_both_is_dulled_and_the_computers_microphone_would_help() {
        let mut devices = with_a_headset(DeviceConnection::Bluetooth);
        let dulled = devices.dulled_headset().unwrap();
        assert_eq!(dulled.headset, &devices.outputs[1]);
        assert_eq!(dulled.instead, Some(&devices.inputs[0]));

        devices.input = picked("2");
        devices.output = picked("4");
        assert!(
            devices.dulled_headset().is_some(),
            "picked, not the default"
        );
        devices.inputs.remove(0);
        let dulled = devices.dulled_headset().unwrap();
        assert_eq!(dulled.instead, None, "a computer without a microphone");
    }

    #[test]
    fn sound_comes_out_where_the_output_in_use_does() {
        let output = |id: &str, is_default, plays_on| AudioDevice {
            is_default,
            plays_on,
            ..device(id, id)
        };
        let mut devices = AudioDevices {
            outputs: vec![
                output("socket", false, PlaysOn::Headphones),
                output("inside", true, PlaysOn::Speakers),
                output("bluetooth", false, PlaysOn::NotKnown),
            ],
            ..AudioDevices::default()
        };
        assert_eq!(devices.plays_on(), PlaysOn::Speakers, "the default");
        devices.output = picked("socket");
        assert_eq!(devices.plays_on(), PlaysOn::Headphones);
        devices.output.switch_failed = Some("no".into());
        assert_eq!(devices.plays_on(), PlaysOn::NotKnown, "it's on another");
        devices.output = picked("bluetooth");
        assert_eq!(devices.plays_on(), PlaysOn::NotKnown);
        devices.output = picked("gone");
        assert_eq!(devices.plays_on(), PlaysOn::NotKnown);
        assert_eq!(AudioDevices::default().plays_on(), PlaysOn::NotKnown);
    }

    #[test]
    fn a_headset_for_one_of_the_two_or_with_a_cable_isnt_dulled() {
        let mut devices = with_a_headset(DeviceConnection::Bluetooth);
        devices.input = picked("1");
        assert_eq!(devices.dulled_headset(), None, "it only plays");
        devices = with_a_headset(DeviceConnection::Bluetooth);
        devices.output = picked("3");
        assert_eq!(devices.dulled_headset(), None, "it only listens");
        devices = with_a_headset(DeviceConnection::Bluetooth);
        devices.inputs[1].name = "Another Headset".into();
        assert_eq!(devices.dulled_headset(), None, "two of them, one for each");
        devices = with_a_headset(DeviceConnection::Other);
        assert_eq!(devices.dulled_headset(), None, "a cable has room for both");
        assert_eq!(
            AudioDevices::default().dulled_headset(),
            None,
            "none listed"
        );
    }

    fn pick(id: &str, name: &str) -> Option<ChosenDevice> {
        Some(ChosenDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
        })
    }

    fn using(chosen: Option<ChosenDevice>, present: &[AudioDevice]) -> (Option<&str>, bool) {
        let (found, missing) = resolve(chosen.as_ref(), Some(present));
        let id = found.map(|d| present.iter().find(|p| p.id == d.id).unwrap().id.as_str());
        (id, missing)
    }

    #[test]
    fn a_pick_is_found_by_its_id_and_name_then_by_its_name() {
        let present = [device("41", "USB Microphone"), device("7", "Built-in")];
        assert_eq!(
            using(pick("41", "USB Microphone"), &present),
            (Some("41"), false)
        );
        assert_eq!(
            using(pick("12", "USB Microphone"), &present),
            (Some("41"), false),
            "a new id, the same name"
        );
    }

    #[test]
    fn an_id_reused_by_another_device_isnt_taken_for_the_pick() {
        // Linux numbers by position: the headset left, the microphone moved up.
        let present = [
            device("index:1", "Built-in"),
            device("index:2", "USB Microphone"),
        ];
        assert_eq!(
            using(pick("index:2", "USB Headset"), &present),
            (None, true)
        );
        let both = [
            device("index:2", "USB Microphone"),
            device("index:3", "USB Headset"),
        ];
        assert_eq!(
            using(pick("index:2", "USB Headset"), &both),
            (Some("index:3"), false),
            "found by its name"
        );
    }

    #[test]
    fn a_pick_thats_gone_leaves_the_default_and_says_so() {
        let present = [device("7", "Built-in")];
        assert_eq!(using(pick("41", "USB Microphone"), &present), (None, true));
    }

    #[test]
    fn a_nameless_pick_is_found_by_its_id_alone() {
        let present = [device("41", "USB Microphone")];
        assert_eq!(using(pick("41", ""), &present), (Some("41"), false));
        assert_eq!(using(pick("12", ""), &present), (None, true));
    }

    #[test]
    fn no_pick_follows_the_default_and_an_unlisted_pick_is_trusted() {
        assert_eq!(resolve(None, Some(&[])), (None, false));
        let (found, missing) = resolve(pick("41", "USB Microphone").as_ref(), None);
        assert_eq!(found, pick("41", "USB Microphone"));
        assert!(!missing);
    }
}
