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
//!   number can change when a device is plugged in again, and can be reused by another
//!   device; picks are found by client-core's rule (`find_device`: id with name, then
//!   name), here as in client-core, so both agree on which device a pick is. With the stand-in selected, libwebrtc follows the system
//!   default by itself; when a picked device is unplugged, it falls back to the default
//!   by itself too.
//! - **Linux** (PulseAudio) lists a stand-in first as well (`default: <name>`), and
//!   numbers the others by position (`index:N`), which changes as devices come and go.
//! - **Windows** lists no stand-in (which one is the default is asked of Windows itself,
//!   [`crate::headphones`]), and ids are the endpoints' own (stable). Until a
//!   device is picked, it's the default communications device, which our webrtc-sys names
//!   from the list: asked for as the default for calls, Windows would turn every other
//!   program down (#881, `tests/windows_call.rs`). Once one is
//!   picked, the SDK has no way back to "whatever the default is". Asking for the
//!   default then fails with `CallError::RestartNeeded` instead of pretending, and
//!   client-core shows it (`DeviceChoice::switch_failed`). A device that goes away under a
//!   call stops for good there: [`crate::lost`] starts it again.
//! - libwebrtc does tell about device changes (`AudioDeviceObserver::OnDevicesUpdated`,
//!   on macOS and Windows), but the SDK doesn't pass that on. So a call lists again every
//!   [`POLL`] and reports what changed.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use livekit::prelude::{AudioError, PlatformAudio};
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use tokio::task::JoinHandle;
use yapp_client_core::call::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, CallError, CallEvent, CallEvents, ChosenDevice,
    DeviceConnection, DeviceKind, PlaysOn, find_device,
};

/// The particular microphone, and speakers, selected in this run of the app, by id.
/// Process-wide, like libwebrtc's device module, which outlives calls and keeps its
/// selection. Where the SDK lists no default stand-in (Windows), there's then no way
/// back to the system default until the app restarts.
static PICKED: [Mutex<Option<String>>; 2] = [Mutex::new(None), Mutex::new(None)];

/// How the last switch under a running device went, until [`switched`] takes it.
static SWITCHED: [Mutex<Option<Switched>>; 2] = [Mutex::new(None), Mutex::new(None)];

/// Held while playout is stopped and started again, by a switch of speakers ([`select`])
/// and by a restart ([`crate::playout`], [`crate::lost`]), so that the steps of one
/// don't fall between the steps of the other.
pub(crate) static PLAYOUT: Mutex<()> = Mutex::new(());

/// As [`PLAYOUT`], for the microphone.
pub(crate) static CAPTURE: Mutex<()> = Mutex::new(());

/// How a switch of a device that ran went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switched {
    /// It runs, opened anew.
    Reopened,
    /// It was stopped, and may not run any more.
    Failed,
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The device selected in this run of the app, by id; `None` while it's the default.
#[cfg(target_os = "windows")]
pub(crate) fn picked(kind: DeviceKind) -> Option<String> {
    locked(&PICKED[kind as usize]).clone()
}

/// How the last switch of `kind` went, if there was one since this was last asked.
#[cfg(target_os = "windows")]
pub(crate) fn switched(kind: DeviceKind) -> Option<Switched> {
    locked(&SWITCHED[kind as usize]).take()
}

/// Whether `kind` is set up: on a device, or meant to be.
pub(crate) fn runs(kind: DeviceKind) -> bool {
    let runtime = LkRuntime::instance();
    let factory = runtime.pc_factory();
    match kind {
        // Muted, silence is sent and the microphone's device is closed.
        DeviceKind::Input => factory.recording_is_initialized() && !factory.adm_recording_silent(),
        DeviceKind::Output => factory.playout_is_initialized(),
    }
}

/// Whether libwebrtc asked for `kind` and hasn't stopped it since, also where it couldn't be
/// opened ([`runs`] says no then). Not a microphone that's muted.
#[cfg(target_os = "windows")]
pub(crate) fn meant(kind: DeviceKind) -> bool {
    let runtime = LkRuntime::instance();
    let factory = runtime.pc_factory();
    match kind {
        DeviceKind::Input => factory.adm_recording_asked() && !factory.adm_recording_silent(),
        DeviceKind::Output => factory.adm_playout_asked(),
    }
}

/// What the device is called that carries the sound of a program you share on macOS
/// (`crate::capture`'s `mac_programs`). Only this app sees it, but there it's among the
/// microphones: it's left out of the lists by this name.
pub(crate) const CARRIES_A_PROGRAM: &str = "YAPP: the sound of a program";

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
    #[cfg(target_os = "windows")]
    let windows = crate::headphones::Windows::open();
    let ours = |kind| {
        let listed = sdk_list(platform, kind);
        let devices = tidy(&listed).into_iter().map(|(_, device)| AudioDevice {
            connection: connection(&device.id),
            ..device
        });
        #[allow(unused_mut)] // Linux has nothing to add.
        let mut devices: Vec<_> = devices.collect();
        #[cfg(target_os = "windows")]
        if let Some(windows) = &windows {
            windows.tell(kind, &mut devices);
        }
        #[cfg(target_os = "macos")]
        if kind == DeviceKind::Output {
            for device in &mut devices {
                if let Ok(number) = device.id.as_str().parse() {
                    device.plays_on = crate::core_audio::plays_on(number);
                }
            }
        }
        devices
    };
    AudioDeviceLists {
        inputs: ours(DeviceKind::Input),
        outputs: ours(DeviceKind::Output),
    }
}

/// How `device` is connected. Not in the SDK's list; on macOS its id there is CoreAudio's
/// number for it, and CoreAudio says. The other systems aren't asked yet.
fn connection(device: &AudioDeviceId) -> DeviceConnection {
    #[cfg(target_os = "macos")]
    if let Ok(number) = device.as_str().parse() {
        return crate::core_audio::connection(number);
    }
    let _ = device;
    DeviceConnection::Other
}

/// The SDK's list of `kind`, as `(id, name)`.
fn sdk_list(platform: &PlatformAudio, kind: DeviceKind) -> Vec<(String, String)> {
    match kind {
        DeviceKind::Input => platform
            .recording_devices()
            .map(|d| (d.id.as_str().to_owned(), d.name))
            .collect(),
        DeviceKind::Output => platform
            .playout_devices()
            .map(|d| (d.id.as_str().to_owned(), d.name))
            .collect(),
    }
}

/// What [`select`] does with a picked device that isn't there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IfGone {
    /// Fail, changing nothing.
    Fail,
    /// Use the system default instead (and still fail, saying so).
    UseDefault,
}

/// Use `device` as the microphone or speakers (`None`: the system default), found in
/// the SDK's list by client-core's own rule ([`find_device`]): now, or from the start if
/// the call isn't capturing or playing yet. Blocks while the sound card restarts.
pub(crate) fn select(
    platform: &PlatformAudio,
    kind: DeviceKind,
    device: Option<&ChosenDevice>,
    if_gone: IfGone,
) -> Result<(), CallError> {
    let listed = sdk_list(platform, kind);
    let picked_before = locked(&PICKED[kind as usize]).is_some();
    let position = match pick(device, &listed, picked_before) {
        Pick::Device(i) => i,
        Pick::Leave => return Ok(()),
        Pick::NoWayBack => return Err(CallError::RestartNeeded),
        Pick::Gone => {
            let gone = format!("{} isn't there now", what(kind));
            if if_gone == IfGone::UseDefault {
                select(platform, kind, None, IfGone::Fail)?;
                return Err(CallError::Devices(format!(
                    "{gone}; using the system default"
                )));
            }
            return Err(CallError::Devices(gone));
        }
    };
    let (id, name) = &listed[position];
    let _alone = locked(match kind {
        DeviceKind::Input => &CAPTURE,
        DeviceKind::Output => &PLAYOUT,
    });
    let ran = runs(kind);
    let switched = match kind {
        DeviceKind::Input => platform
            .recording_devices()
            .find(|d| d.id.as_str() == id)
            .map(|d| platform.switch_recording_device(&d.id)),
        DeviceKind::Output => platform
            .playout_devices()
            .find(|d| d.id.as_str() == id)
            .map(|d| platform.switch_playout_device(&d.id)),
    };
    let Some(switched) = switched else {
        return Err(CallError::Devices(format!("{} went away", what(kind))));
    };
    if ran {
        *locked(&SWITCHED[kind as usize]) = Some(match &switched {
            Ok(()) => Switched::Reopened,
            Err(_) => Switched::Failed,
        });
    }
    // Named to the device module, though it may not have started on it.
    if !matches!(switched, Err(AudioError::DeviceNotFound)) {
        *locked(&PICKED[kind as usize]) = stands_for(id, name).is_none().then(|| id.clone());
    }
    switched.map_err(devices_error)
}

fn what(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Input => "that microphone",
        DeviceKind::Output => "those speakers",
    }
}

/// Lists the devices every [`POLL`] while the call lasts, and reports a change on
/// `events`. `last` is the list the call started with.
pub(crate) fn watch(
    platform: PlatformAudio,
    mut last: AudioDeviceLists,
    events: CallEvents,
) -> JoinHandle<()> {
    yapp_client_core::spawning::spawn(async move {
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
    /// The entry at this position.
    Device(usize),
    /// The picked device isn't there.
    Gone,
    /// The system default, with no stand-in entry to select, and nothing picked in this
    /// run (Windows): libwebrtc's own choice is the default.
    Leave,
    /// The system default, with no stand-in entry, after a device was picked in this
    /// run: the SDK can't go back to the default.
    NoWayBack,
}

fn pick(device: Option<&ChosenDevice>, listed: &[(String, String)], picked_before: bool) -> Pick {
    match device {
        Some(device) => {
            let ours = tidy(listed);
            let devices: Vec<_> = ours.iter().map(|(_, d)| d.clone()).collect();
            match find_device(device, &devices) {
                Some(found) => {
                    let at = devices.iter().position(|d| d == found);
                    at.map_or(Pick::Gone, |i| Pick::Device(ours[i].0))
                }
                None => Pick::Gone,
            }
        }
        None => match listed
            .iter()
            .position(|(id, name)| stands_for(id, name).is_some())
        {
            Some(i) => Pick::Device(i),
            None if picked_before => Pick::NoWayBack,
            None => Pick::Leave,
        },
    }
}

/// The SDK's list made ours, each with its position in the SDK's list: without the
/// system-default stand-in, the device it stands for marked as the default, and without the one
/// that [`CARRIES_A_PROGRAM`].
fn tidy(listed: &[(String, String)]) -> Vec<(usize, AudioDevice)> {
    let default = listed.iter().find_map(|(id, name)| stands_for(id, name));
    listed
        .iter()
        .enumerate()
        .filter(|(_, (id, name))| stands_for(id, name).is_none() && name != CARRIES_A_PROGRAM)
        .map(|(i, (id, name))| {
            let device = AudioDevice {
                is_default: default == Some(name.as_str()),
                id: AudioDeviceId::new(id.clone()),
                name: name.clone(),
                connection: DeviceConnection::Other,
                plays_on: PlaysOn::NotKnown,
            };
            (i, device)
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

    fn ours(entries: &[(&str, &str)]) -> Vec<AudioDevice> {
        tidy(&raw(entries)).into_iter().map(|(_, d)| d).collect()
    }

    /// Else it would come up as a microphone while you share a program's sound.
    #[test]
    fn the_device_that_carries_a_programs_sound_is_no_microphone() {
        let listed = [
            ("default", "default (Desk)"),
            ("7", CARRIES_A_PROGRAM),
            ("9", "Desk"),
        ];
        let devices = ours(&listed);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "Desk");
        assert_eq!(tidy(&raw(&listed))[0].0, 2, "where the SDK has it");
    }

    fn chosen(id: &str, name: &str) -> ChosenDevice {
        ChosenDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
        }
    }

    #[test]
    fn macos_default_stand_in_is_hidden_and_marks_the_device_it_stands_for() {
        let listed = ours(&[
            ("default", "default (MacBook Pro Microphone)"),
            ("91", "USB Microphone"),
            ("73", "MacBook Pro Microphone"),
        ]);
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
        let listed = ours(&[("index:0", "default: Headset"), ("index:1", "Headset")]);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].is_default);
    }

    #[test]
    fn windows_lists_are_kept_as_they_are() {
        let listed = ours(&[("{0.0.1}.{a}", "Mic"), ("{0.0.1}.{b}", "Headset")]);
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(|d| !d.is_default), "unknown, not guessed");
    }

    #[test]
    fn the_system_default_selects_the_stand_in_where_there_is_one() {
        let mac = raw(&[("default", "default (Mic)"), ("73", "Mic")]);
        assert_eq!(pick(None, &mac, true), Pick::Device(0));
        let windows = raw(&[("{a}", "Mic")]);
        assert_eq!(
            pick(None, &windows, false),
            Pick::Leave,
            "nothing picked yet"
        );
        assert_eq!(
            pick(None, &windows, true),
            Pick::NoWayBack,
            "said, not pretended"
        );
    }

    #[test]
    fn a_picked_device_is_found_by_client_cores_rule() {
        let mac = raw(&[("default", "default (Mic)"), ("73", "Mic"), ("91", "USB")]);
        assert_eq!(
            pick(Some(&chosen("91", "USB")), &mac, false),
            Pick::Device(2)
        );
        assert_eq!(
            pick(Some(&chosen("12", "USB")), &mac, false),
            Pick::Device(2),
            "renumbered: found by name"
        );
        assert_eq!(pick(Some(&chosen("12", "Gone")), &mac, false), Pick::Gone);
        let linux = raw(&[
            ("index:0", "default: Mic"),
            ("index:1", "Mic"),
            ("index:2", "USB Mic"),
        ]);
        assert_eq!(
            pick(Some(&chosen("index:2", "USB Headset")), &linux, false),
            Pick::Gone,
            "a reused number isn't the headset"
        );
    }
}
