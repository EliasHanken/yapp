//! Bluetooth among the devices a call uses (fast voice slice 3,
//! docs/plans/2026-12-20-fast-voice.md "Bluetooth warning"): what the app tells you so
//! that a slow or muffled call has a reason you can act on.
//!
//! Two signals, either enough:
//! - **The device's transport**, as the engine lists it ([`AudioDevice::bluetooth`]):
//!   macOS and Windows tell; Linux doesn't, so there it's never set.
//! - **A microphone recording at [`CALL_MODE_RATE`] or below**: a headset in its call
//!   mode (HFP), on every system. A call's engine reports its rate
//!   ([`CallEvent::MicrophoneRate`](super::CallEvent::MicrophoneRate)); an app's own
//!   microphone test can pass its own.
//!
//! The cost (estimates, the plan's latency budget): Bluetooth speakers add about
//! 100–250 ms; a headset's microphone in call mode adds 20–60 ms and records at 16 kHz,
//! which also keeps Strong noise suppression from running.

use super::devices::{AudioDevice, AudioDevices, DeviceChoice};
use crate::client::ClientHandle;

/// The highest rate a microphone records at in a headset's call mode (HFP's wideband;
/// narrowband is 8 kHz). Microphones made for voice record at 44.1 kHz or more.
pub const CALL_MODE_RATE: u32 = 16_000;

/// Which of the devices in use are Bluetooth, as far as this system can tell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bluetooth {
    /// The microphone: Bluetooth by its transport, or recording in a headset's call mode.
    pub microphone: bool,
    /// The speakers, by their transport.
    pub speakers: bool,
}

impl Bluetooth {
    pub fn any(self) -> bool {
        self.microphone || self.speakers
    }
}

impl AudioDevices {
    /// The microphone used now, if listed: the pick, or the system's default when
    /// following it (or standing in for a pick that isn't there).
    pub fn input_in_use(&self) -> Option<&AudioDevice> {
        in_use(&self.input, &self.inputs)
    }

    /// The speakers used now, as [`Self::input_in_use`].
    pub fn output_in_use(&self) -> Option<&AudioDevice> {
        in_use(&self.output, &self.outputs)
    }

    /// Bluetooth among the devices used now, with `microphone_rate` (what the microphone
    /// records at, if known) as the second signal for the microphone.
    pub fn bluetooth(&self, microphone_rate: Option<u32>) -> Bluetooth {
        let call_mode = microphone_rate.is_some_and(|rate| rate > 0 && rate <= CALL_MODE_RATE);
        Bluetooth {
            microphone: call_mode || self.input_in_use().is_some_and(|d| d.bluetooth),
            speakers: self.output_in_use().is_some_and(|d| d.bluetooth),
        }
    }
}

fn in_use<'a>(choice: &DeviceChoice, present: &'a [AudioDevice]) -> Option<&'a AudioDevice> {
    match &choice.using {
        Some(id) => present.iter().find(|d| &d.id == id),
        None => present.iter().find(|d| d.is_default),
    }
}

impl ClientHandle {
    /// What the call's microphone records at, in Hz: `None` outside a call, or until its
    /// engine says. Changes come with
    /// [`ClientEvent::AudioDevicesChanged`](crate::ClientEvent::AudioDevicesChanged).
    pub fn microphone_rate(&self) -> Option<u32> {
        self.shared.calls.microphone_rate()
    }

    /// Bluetooth among the devices used now, the call's microphone rate included.
    pub fn bluetooth(&self) -> Bluetooth {
        self.audio_devices().bluetooth(self.microphone_rate())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call::{AudioDeviceId, ChosenDevice};

    fn device(id: &str, name: &str, is_default: bool, bluetooth: bool) -> AudioDevice {
        AudioDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
            is_default,
            bluetooth,
        }
    }

    fn laptop_and_headset() -> AudioDevices {
        AudioDevices {
            inputs: vec![
                device("1", "MacBook Pro Microphone", true, false),
                device("2", "AirPods Pro", false, true),
            ],
            outputs: vec![
                device("3", "MacBook Pro Speakers", false, false),
                device("4", "AirPods Pro", true, true),
            ],
            ..AudioDevices::default()
        }
    }

    fn picked(id: &str, name: &str) -> DeviceChoice {
        DeviceChoice {
            chosen: Some(ChosenDevice {
                id: AudioDeviceId::new(id),
                name: name.into(),
            }),
            using: Some(AudioDeviceId::new(id)),
            ..DeviceChoice::default()
        }
    }

    #[test]
    fn following_the_default_goes_by_the_default_device() {
        let devices = laptop_and_headset();
        assert_eq!(
            devices.bluetooth(None),
            Bluetooth {
                microphone: false,
                speakers: true
            }
        );
        assert_eq!(devices.output_in_use().unwrap().name, "AirPods Pro");
    }

    #[test]
    fn a_pick_goes_by_the_picked_device() {
        let devices = AudioDevices {
            input: picked("2", "AirPods Pro"),
            output: picked("3", "MacBook Pro Speakers"),
            ..laptop_and_headset()
        };
        assert_eq!(
            devices.bluetooth(None),
            Bluetooth {
                microphone: true,
                speakers: false
            }
        );
    }

    #[test]
    fn a_missing_pick_goes_by_the_default_standing_in() {
        let devices = AudioDevices {
            output: DeviceChoice {
                chosen: Some(ChosenDevice {
                    id: AudioDeviceId::new("9"),
                    name: "USB speakers".into(),
                }),
                using: None,
                missing: true,
                switch_failed: None,
            },
            ..laptop_and_headset()
        };
        assert!(devices.bluetooth(None).speakers, "AirPods stand in");
    }

    #[test]
    fn a_microphone_in_call_mode_counts_whatever_its_transport_says() {
        // Linux lists no transport: the rate alone tells.
        let devices = AudioDevices {
            inputs: vec![device("default", "Headset", true, false)],
            ..AudioDevices::default()
        };
        assert!(!devices.bluetooth(None).microphone, "nothing to go by");
        assert!(!devices.bluetooth(Some(48_000)).microphone);
        assert!(
            !devices.bluetooth(Some(24_000)).microphone,
            "above call mode"
        );
        assert!(
            devices.bluetooth(Some(16_000)).microphone,
            "wideband call mode"
        );
        assert!(devices.bluetooth(Some(8_000)).microphone, "narrowband");
        assert!(!devices.bluetooth(Some(0)).microphone, "not a rate");
        assert!(!devices.bluetooth(Some(16_000)).speakers);
    }

    #[test]
    fn nothing_listed_is_nothing_known() {
        let devices = AudioDevices::default();
        assert_eq!(devices.bluetooth(None), Bluetooth::default());
        assert!(!Bluetooth::default().any());
    }
}
