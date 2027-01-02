//! The microphone and speakers dropdowns' options: the system default first (naming the
//! device it is, when the system says), then each device, then your pick if it's
//! unplugged.

use yapp_client_core::call::{AudioDevice, AudioDeviceId, DeviceChoice};

use crate::dropdown::DropdownOption;

/// One option: the system default, a device that's there, or your pick while it's
/// unplugged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeviceRow {
    pub label: String,
    pub detail: Option<String>,
    pub selected: bool,
    /// What picking it asks for: a device, or `None` to follow the system default.
    pub target: Option<AudioDeviceId>,
    /// An unplugged pick can't be picked again until it's back.
    pub enabled: bool,
}

/// The rows for one kind of device.
pub(crate) fn device_rows(present: &[AudioDevice], choice: &DeviceChoice) -> Vec<DeviceRow> {
    let default = match present.iter().find(|d| d.is_default) {
        Some(d) => format!("System default ({})", d.name),
        None => "System default".to_owned(),
    };
    let mut rows = vec![DeviceRow {
        label: default,
        detail: None,
        selected: choice.chosen.is_none(),
        target: None,
        enabled: true,
    }];
    rows.extend(present.iter().map(|d| DeviceRow {
        label: d.name.clone(),
        detail: None,
        selected: !choice.missing && choice.using.as_ref() == Some(&d.id),
        target: Some(d.id.clone()),
        enabled: true,
    }));
    if let (true, Some(pick)) = (choice.missing, &choice.chosen) {
        rows.push(DeviceRow {
            label: pick.name.clone(),
            detail: Some("Not connected: the system default stands in".into()),
            selected: true,
            target: None,
            enabled: false,
        });
    }
    rows
}

/// The rows as a dropdown's options, and which one is picked.
pub(super) fn options(rows: &[DeviceRow]) -> (Vec<DropdownOption>, Option<usize>) {
    let options = rows
        .iter()
        .map(|row| DropdownOption {
            detail: row.detail.clone().map(Into::into),
            enabled: row.enabled,
            ..DropdownOption::new(row.label.clone())
        })
        .collect();
    (options, rows.iter().position(|r| r.selected))
}

/// What to say under the dropdown about the pick: why it isn't what's used.
pub(super) fn note(rows: &[DeviceRow]) -> Option<String> {
    let gone = rows.iter().find(|r| r.selected && !r.enabled)?;
    Some(format!(
        "{} isn't connected: the system default stands in.",
        gone.label
    ))
}

/// What to say while you hear through and talk into `headset`, over Bluetooth.
pub(super) fn dulled_note(headset: &AudioDevice) -> String {
    format!(
        "{} plays in mono and sounds duller while its own microphone is in use.",
        headset.name
    )
}

/// The microphone or speakers to open outside a call, by name: your pick while it's
/// there, else `None` for the system default.
pub(crate) fn device_to_open(choice: &DeviceChoice) -> Option<String> {
    let pick = choice.chosen.as_ref().filter(|_| !choice.missing)?;
    Some(pick.name.clone())
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::{ChosenDevice, DeviceConnection, PlaysOn};

    use super::*;

    fn device(id: &str, name: &str, is_default: bool) -> AudioDevice {
        AudioDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
            is_default,
            connection: DeviceConnection::Other,
            plays_on: PlaysOn::NotKnown,
        }
    }

    fn chosen(id: &str, name: &str) -> Option<ChosenDevice> {
        Some(ChosenDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
        })
    }

    fn missing_headset() -> DeviceChoice {
        DeviceChoice {
            chosen: chosen("9", "USB Headset"),
            using: None,
            missing: true,
            ..DeviceChoice::default()
        }
    }

    #[test]
    fn the_system_default_comes_first_and_names_the_device_it_is() {
        let present = [
            device("1", "MacBook Pro Microphone", true),
            device("2", "USB Mic", false),
        ];
        let rows = device_rows(&present, &DeviceChoice::default());
        let labels: Vec<_> = rows
            .iter()
            .map(|r| (r.label.as_str(), r.selected))
            .collect();
        assert_eq!(
            labels,
            [
                ("System default (MacBook Pro Microphone)", true),
                ("MacBook Pro Microphone", false),
                ("USB Mic", false),
            ]
        );
        assert_eq!(rows[0].target, None, "picking it follows the default");
        assert_eq!(rows[2].target, Some(AudioDeviceId::new("2")));
    }

    #[test]
    fn your_pick_is_checked_and_a_missing_one_says_so() {
        let present = [device("1", "MacBook Pro Microphone", false)];
        let picked = DeviceChoice {
            chosen: chosen("1", "MacBook Pro Microphone"),
            using: Some(AudioDeviceId::new("1")),
            ..DeviceChoice::default()
        };
        let rows = device_rows(&present, &picked);
        assert_eq!(
            rows[0].label, "System default",
            "no default known: just the words"
        );
        assert!(rows[1].selected && !rows[0].selected);

        let rows = device_rows(&present, &missing_headset());
        let last = rows.last().expect("the missing pick is listed");
        assert_eq!(last.label, "USB Headset");
        assert_eq!(
            last.detail.as_deref(),
            Some("Not connected: the system default stands in")
        );
        assert!(last.selected, "still your pick");
        assert_eq!(last.target, None, "can't be picked while it's gone");
    }

    #[test]
    fn the_dropdown_shows_the_pick_and_the_system_default_names_its_device() {
        let present = [
            device("1", "MacBook Pro Microphone", true),
            device("2", "iPhone Microphone", false),
        ];
        let (options, selected) = options(&device_rows(&present, &DeviceChoice::default()));
        let labels: Vec<_> = options.iter().map(|o| o.label.as_ref()).collect();
        assert_eq!(
            labels,
            [
                "System default (MacBook Pro Microphone)",
                "MacBook Pro Microphone",
                "iPhone Microphone",
            ]
        );
        assert_eq!(selected, Some(0));
        assert!(options.iter().all(|o| o.enabled && o.detail.is_none()));
    }

    #[test]
    fn an_unplugged_pick_shows_as_picked_cant_be_picked_and_says_why() {
        let present = [device("1", "MacBook Pro Microphone", true)];
        let rows = device_rows(&present, &missing_headset());
        let (options, selected) = options(&rows);
        assert_eq!(selected, Some(2));
        assert_eq!(options[2].label.as_ref(), "USB Headset");
        assert!(!options[2].enabled);
        assert_eq!(
            note(&rows).as_deref(),
            Some("USB Headset isn't connected: the system default stands in.")
        );
        assert_eq!(
            note(&device_rows(&present, &DeviceChoice::default())),
            None,
            "nothing to say about a pick that's there"
        );
    }

    #[test]
    fn the_mic_test_opens_your_pick_while_its_there() {
        assert_eq!(device_to_open(&DeviceChoice::default()), None);
        let picked = DeviceChoice {
            chosen: chosen("2", "iPhone Microphone"),
            using: Some(AudioDeviceId::new("2")),
            ..DeviceChoice::default()
        };
        assert_eq!(
            device_to_open(&picked).as_deref(),
            Some("iPhone Microphone")
        );
        assert_eq!(
            device_to_open(&missing_headset()),
            None,
            "gone: the default"
        );
    }
}
