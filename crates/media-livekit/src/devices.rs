//! The microphones and speakers, through libwebrtc's device module (`PlatformAudio`).
//!
//! Kept thin, because nothing here can run in CI or tests (no real devices there, and
//! tests must never open a microphone): client-core decides what to use
//! (`call::devices`, tested with a fake engine), and this only lists and switches.
//!
//! What libwebrtc does underneath, read from its source at the commit our prebuilt is
//! built from (webrtc-sdk/webrtc a6e4448, `modules/audio_device/`):
//! - **Listing never starts capture.** The first `PlatformAudio` creates and `Init()`s
//!   the device module: on macOS that sets up buffers and listens for device changes,
//!   nothing more. Capture starts only when a call sends from the device track, so no
//!   permission prompt comes from listing.
//! - **macOS** lists the system default first, as a stand-in entry (id `default`, name
//!   `default (<its name>)`), then every device under CoreAudio's number for it. That
//!   number can change when a device is plugged in again, which is why client-core also
//!   matches picks by name. With the stand-in selected, libwebrtc follows the system
//!   default by itself; when a picked device is unplugged, it falls back to the default
//!   by itself too.
//! - **Linux** (PulseAudio) lists a stand-in first as well (`default: <name>`), and
//!   numbers the others by position (`index:N`), which changes as devices come and go.
//! - **Windows** lists no stand-in, and ids are the endpoints' own (stable). Until a
//!   device is picked, libwebrtc uses the default communications device; once one is
//!   picked, the SDK has no way back to "whatever the default is", so following the
//!   system default again takes a restart of the app. Not built or tried on Windows.
//! - libwebrtc does tell about device changes (`AudioDeviceObserver::OnDevicesUpdated`,
//!   on macOS and Windows), but the SDK doesn't pass that on. So a call lists again every
//!   [`POLL`] and reports what changed.

use std::time::Duration;

use livekit::prelude::{AudioError, PlatformAudio};
use tokio::task::JoinHandle;
use yapp_client_core::call::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, CallError, CallEvent, CallEvents, DeviceSelection,
};

/// How often a call lists the devices to notice one plugged in or out. A listing took
/// 5.8 ms on the reference Mac (median of 50; 2 microphones and 5 outputs; the ignored
/// `listing_cost` test below), on a blocking thread and libwebrtc's worker thread: every
/// 2 s that is 0.3% of one core, and a device that goes away is noticed within 2 s.
/// Only while a call is up.
pub(crate) const POLL: Duration = Duration::from_secs(2);

/// The devices there are now. Blocks (the first time in a process, libwebrtc starts its
/// device module, about 124 ms on the reference Mac): not on an async worker.
pub(crate) fn list() -> Result<AudioDeviceLists, CallError> {
    let platform = PlatformAudio::new().map_err(devices_error)?;
    Ok(list_with(&platform))
}

/// [`list`], with the device module already open.
pub(crate) fn list_with(platform: &PlatformAudio) -> AudioDeviceLists {
    let inputs = platform
        .recording_devices()
        .map(|d| (d.id.as_str().to_owned(), d.name))
        .collect();
    let outputs = platform
        .playout_devices()
        .map(|d| (d.id.as_str().to_owned(), d.name))
        .collect();
    AudioDeviceLists {
        inputs: tidy(inputs),
        outputs: tidy(outputs),
    }
}

/// What [`select`] does with a picked device that isn't there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IfGone {
    /// Fail, changing nothing for that kind of device.
    Fail,
    /// Use the system default instead.
    UseDefault,
}

/// Use `selection`'s devices: now, or from the start if the call isn't sending or
/// playing yet. Blocks while the sound card restarts.
pub(crate) fn select(
    platform: &PlatformAudio,
    selection: &DeviceSelection,
    if_gone: IfGone,
) -> Result<(), CallError> {
    let inputs: Vec<_> = platform.recording_devices().collect();
    let listed: Vec<_> = inputs
        .iter()
        .map(|d| (d.id.as_str(), d.name.as_str()))
        .collect();
    if let Some(i) = target(
        selection.input.as_ref(),
        &listed,
        if_gone,
        "that microphone",
    )? {
        platform
            .switch_recording_device(&inputs[i].id)
            .map_err(devices_error)?;
    }
    let outputs: Vec<_> = platform.playout_devices().collect();
    let listed: Vec<_> = outputs
        .iter()
        .map(|d| (d.id.as_str(), d.name.as_str()))
        .collect();
    if let Some(i) = target(
        selection.output.as_ref(),
        &listed,
        if_gone,
        "those speakers",
    )? {
        platform
            .switch_playout_device(&outputs[i].id)
            .map_err(devices_error)?;
    }
    Ok(())
}

/// The position in `listed` to switch to, if any.
fn target(
    id: Option<&AudioDeviceId>,
    listed: &[(&str, &str)],
    if_gone: IfGone,
    what: &str,
) -> Result<Option<usize>, CallError> {
    match (pick(id, listed), if_gone) {
        (Pick::Device(i), _) => Ok(Some(i)),
        (Pick::Leave, _) => Ok(None),
        (Pick::Gone, IfGone::Fail) => Err(CallError::Devices(format!("{what} isn't there now"))),
        (Pick::Gone, IfGone::UseDefault) => {
            tracing::info!("{what} isn't there now: using the system default");
            target(None, listed, if_gone, what)
        }
    }
}

/// Lists the devices every [`POLL`] while the call lasts, and reports a change on
/// `events`. `last` is the list the call started with.
pub(crate) fn watch(
    platform: PlatformAudio,
    mut last: AudioDeviceLists,
    events: CallEvents,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tick.tick().await;
            let platform = platform.clone();
            let Ok(now) = tokio::task::spawn_blocking(move || list_with(&platform)).await else {
                return;
            };
            if now != last {
                events.send(CallEvent::DevicesChanged(now.clone()));
                last = now;
            }
        }
    })
}

pub(crate) fn devices_error(e: AudioError) -> CallError {
    CallError::Devices(e.to_string())
}

/// What to switch to, among the devices `(id, name)` as the SDK lists them.
#[derive(Debug, PartialEq, Eq)]
enum Pick {
    /// The device at this position.
    Device(usize),
    /// The picked device isn't there.
    Gone,
    /// The system default, and no stand-in entry to select (Windows): leave libwebrtc's
    /// own choice.
    Leave,
}

fn pick(id: Option<&AudioDeviceId>, listed: &[(&str, &str)]) -> Pick {
    let mut listed = listed.iter().copied().enumerate();
    let found = match id {
        Some(id) => listed.find(|(_, (lid, _))| *lid == id.as_str()),
        None => listed.find(|(_, (lid, name))| stands_for(lid, name).is_some()),
    };
    match (found, id) {
        (Some((i, _)), _) => Pick::Device(i),
        (None, Some(_)) => Pick::Gone,
        (None, None) => Pick::Leave,
    }
}

/// The SDK's list made ours: without the system-default stand-in, and with the device it
/// stands for marked as the default.
fn tidy(listed: Vec<(String, String)>) -> Vec<AudioDevice> {
    let default = listed
        .iter()
        .find_map(|(id, name)| stands_for(id, name).map(str::to_owned));
    listed
        .into_iter()
        .filter(|(id, name)| stands_for(id, name).is_none())
        .map(|(id, name)| AudioDevice {
            is_default: default.as_deref() == Some(name.as_str()),
            id: AudioDeviceId::new(id),
            name,
        })
        .collect()
}

/// If this entry is the system-default stand-in, the name of the device it stands for.
fn stands_for<'a>(id: &str, name: &'a str) -> Option<&'a str> {
    // macOS: id "default", name "default (MacBook Pro Microphone)".
    if id == "default" {
        return name
            .strip_prefix("default (")
            .and_then(|n| n.strip_suffix(')'))
            .or(Some(""));
    }
    // PulseAudio: the first entry, "default: <name>".
    if id == "index:0" {
        return name.strip_prefix("default: ");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long listing takes on this machine: what [`POLL`] costs. Lists the real
    /// devices (never opens them: see the module's notes), so it's run by hand:
    /// `cargo test -p yapp-media-livekit --lib listing_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "lists this machine's real devices; run by hand"]
    fn listing_cost() {
        let started = std::time::Instant::now();
        let platform = PlatformAudio::new().unwrap();
        let opened = started.elapsed();
        let first = list_with(&platform);
        let mut times = Vec::new();
        for _ in 0..50 {
            let at = std::time::Instant::now();
            assert_eq!(
                list_with(&platform),
                first,
                "nothing plugged in or out meanwhile"
            );
            times.push(at.elapsed());
        }
        times.sort();
        println!(
            "device module opened in {opened:?}; {} inputs, {} outputs; a listing takes \
             {:?} (median of 50, {:?}–{:?})",
            first.inputs.len(),
            first.outputs.len(),
            times[25],
            times[0],
            times[49]
        );
    }

    fn raw(entries: &[(&str, &str)]) -> Vec<(String, String)> {
        entries
            .iter()
            .map(|(id, name)| ((*id).to_owned(), (*name).to_owned()))
            .collect()
    }

    #[test]
    fn macos_default_stand_in_is_hidden_and_marks_the_device_it_stands_for() {
        let listed = tidy(raw(&[
            ("default", "default (MacBook Pro Microphone)"),
            ("91", "USB Microphone"),
            ("73", "MacBook Pro Microphone"),
        ]));
        let named: Vec<_> = listed
            .iter()
            .map(|d| (d.id.as_str(), d.name.as_str(), d.is_default))
            .collect();
        assert_eq!(
            named,
            vec![
                ("91", "USB Microphone", false),
                ("73", "MacBook Pro Microphone", true)
            ]
        );
    }

    #[test]
    fn pulseaudio_default_stand_in_is_hidden_too() {
        let listed = tidy(raw(&[
            ("index:0", "default: Headset"),
            ("index:1", "Headset"),
        ]));
        assert_eq!(listed.len(), 1);
        assert!(listed[0].is_default);
    }

    #[test]
    fn windows_lists_are_kept_as_they_are() {
        let listed = tidy(raw(&[("{0.0.1}.{a}", "Mic"), ("{0.0.1}.{b}", "Headset")]));
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(|d| !d.is_default), "unknown, not guessed");
    }

    #[test]
    fn the_system_default_selects_the_stand_in_where_there_is_one() {
        let mac = [("default", "default (Mic)"), ("73", "Mic")];
        assert_eq!(pick(None, &mac), Pick::Device(0));
        let windows = [("{a}", "Mic")];
        assert_eq!(pick(None, &windows), Pick::Leave);
    }

    #[test]
    fn a_picked_device_thats_gone_can_give_way_to_the_default() {
        let mac = [("default", "default (Mic)"), ("73", "Mic")];
        let usb = AudioDeviceId::new("91");
        assert!(target(Some(&usb), &mac, IfGone::Fail, "it").is_err());
        assert_eq!(
            target(Some(&usb), &mac, IfGone::UseDefault, "it").unwrap(),
            Some(0)
        );
    }

    #[test]
    fn a_picked_device_is_selected_by_id_or_reported_gone() {
        let mac = [("default", "default (Mic)"), ("73", "Mic"), ("91", "USB")];
        assert_eq!(pick(Some(&AudioDeviceId::new("91")), &mac), Pick::Device(2));
        assert_eq!(pick(Some(&AudioDeviceId::new("12")), &mac), Pick::Gone);
    }
}
