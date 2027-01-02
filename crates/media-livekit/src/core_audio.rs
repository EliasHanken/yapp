//! What libwebrtc doesn't tell about the sound devices, read from CoreAudio: the outputs'
//! shapes, for playout (`crate::playout`), and how a device is connected, for the lists
//! (`crate::devices`).
//!
//! For the shapes, four properties are read: on the system object, which devices there are; on each
//! device, the streams of its output side; on the first of those, its format; and on a
//! device with one, its UID. The format is the one libwebrtc's device module sets
//! playout up with (it asks the device for `'sfmt'` on its output side, which CoreAudio
//! answers with the first stream's, and which took over twice as long to read here).
//! The UID is the device's lasting name: a device's number is given anew when it is
//! plugged in again, and macOS may well do the same to a headset that changes profile.
//!
//! The sound of one program (`crate::capture`'s `mac_programs`) reads what it needs through
//! here too.
//!
//! A read opens nothing: no capture or playout starts, and no permission is asked for
//! (the microphone's covers capturing alone). Not through libwebrtc, whose listing
//! takes its worker thread and milliseconds (`crate::devices::POLL`), and doesn't tell
//! formats anyway.
#![allow(unsafe_code)] // CoreAudio's C API; each block says why it is sound.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectPropertyScope, AudioObjectPropertySelector,
    kAudioDevicePropertyDataSource, kAudioDevicePropertyDeviceUID, kAudioDevicePropertyMute,
    kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyStreams,
    kAudioDevicePropertyTransportType, kAudioDevicePropertyVolumeScalar,
    kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE,
    kAudioDeviceTransportTypeBuiltIn, kAudioHardwarePropertyDevices,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeOutput, kAudioStreamPropertyVirtualFormat,
};
use objc2_core_audio_types::AudioStreamBasicDescription;
use objc2_core_foundation::{CFRetained, CFString};

use yapp_client_core::call::{DeviceConnection, PlaysOn};

use crate::playout::{Output, Shape};

/// `kAudioObjectSystemObject`: where the list of devices is asked for.
pub(crate) const SYSTEM: AudioObjectID = 1;

/// Every device with an output, and the shape of that output now. Empty if the system
/// won't say.
pub(crate) fn outputs() -> Vec<Output> {
    let devices = address(
        kAudioHardwarePropertyDevices,
        kAudioObjectPropertyScopeGlobal,
    );
    let streams = address(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput);
    // Every audio device, microphones too: those have no stream on the output side.
    ids(SYSTEM, &devices)
        .into_iter()
        .filter_map(|device| {
            let stream = *ids(device, &streams).first()?;
            let shape = shape(stream)?;
            let device = uid(device)?;
            Some(Output { device, shape })
        })
        .collect()
}

/// How `device` is connected; `Other` too if it went away meanwhile.
pub(crate) fn connection(device: AudioObjectID) -> DeviceConnection {
    let kind = number(device, kAudioDevicePropertyTransportType);
    kind.map_or(DeviceConnection::Other, connected_by)
}

/// CoreAudio's word for a connection, as ours.
fn connected_by(kind: u32) -> DeviceConnection {
    #[allow(non_upper_case_globals)] // CoreAudio's names.
    match kind {
        kAudioDeviceTransportTypeBuiltIn => DeviceConnection::BuiltIn,
        kAudioDeviceTransportTypeBluetooth | kAudioDeviceTransportTypeBluetoothLE => {
            DeviceConnection::Bluetooth
        }
        _ => DeviceConnection::Other,
    }
}

/// Where the sound of the output `device` comes out, where that's sure.
pub(crate) fn plays_on(device: AudioObjectID) -> PlaysOn {
    let source = address(
        kAudioDevicePropertyDataSource,
        kAudioObjectPropertyScopeOutput,
    );
    comes_out(connection(device), value(device, &source))
}

/// The Mac's own speakers and its socket say which they are: newer Macs have an output for each,
/// older ones a single one that changes. A Bluetooth speaker can pass for headphones, and what a
/// USB device says wasn't seen on any yet.
fn comes_out(connection: DeviceConnection, source: Option<u32>) -> PlaysOn {
    // IOAudioTypes.h: kIOAudioOutputPortSubTypeInternalSpeaker and its like for headphones.
    const SPEAKER: u32 = u32::from_be_bytes(*b"ispk");
    const HEADPHONES: u32 = u32::from_be_bytes(*b"hdpn");
    match (connection, source) {
        (DeviceConnection::BuiltIn, Some(HEADPHONES)) => PlaysOn::Headphones,
        (DeviceConnection::BuiltIn, Some(SPEAKER)) => PlaysOn::Speakers,
        _ => PlaysOn::NotKnown,
    }
}

/// The objects `object` lists at `address` (the system's devices, a device's streams),
/// by their numbers. Empty if it lists none, or is gone.
fn ids(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> Vec<AudioObjectID> {
    const ID: usize = size_of::<AudioObjectID>();
    let mut ids: Vec<AudioObjectID> = vec![0; size(object, address).unwrap_or(0) / ID];
    if ids.is_empty() {
        return ids;
    }
    // One more plugged in since the size was asked for doesn't fit, and CoreAudio then
    // refuses the read: it is there at the next look.
    // SAFETY: `ids` is a live buffer of that many bytes, of plain numbers.
    let written = unsafe {
        read(
            object,
            address,
            NonNull::from(ids.as_mut_slice()).cast(),
            ids.len() * ID,
        )
    };
    ids.truncate(written.unwrap_or(0) / ID);
    ids
}

/// What `stream` takes now; `None` if it went away meanwhile, or its format is none to
/// play in (no channels, no rate).
fn shape(stream: AudioObjectID) -> Option<Shape> {
    let format = format(stream, kAudioStreamPropertyVirtualFormat)?;
    let (channels, rate) = (format.mChannelsPerFrame, format.mSampleRate);
    // Rates are whole numbers far below `u32`'s end.
    let sound = channels > 0 && (1.0..=f64::from(u32::MAX)).contains(&rate);
    sound.then(|| Shape {
        channels,
        rate: rate.round() as u32,
    })
}

/// `device`'s lasting name; `None` if it went away meanwhile.
fn uid(device: AudioObjectID) -> Option<String> {
    const REFERENCE: usize = size_of::<*const CFString>();
    let address = address(
        kAudioDevicePropertyDeviceUID,
        kAudioObjectPropertyScopeGlobal,
    );
    let mut uid: *const CFString = ptr::null();
    // SAFETY: `uid` is a live slot of that many bytes, which is what CoreAudio writes
    // for this property: a reference to a string.
    let written = unsafe { read(device, &address, NonNull::from(&mut uid).cast(), REFERENCE) }?;
    let uid = NonNull::new(uid.cast_mut()).filter(|_| written == REFERENCE)?;
    // SAFETY: CoreAudio wrote a reference to a `CFString` there, and hands it over
    // retained: releasing it is the caller's part (AudioHardware.h on this property),
    // which dropping this does.
    let uid = unsafe { CFRetained::from_raw(uid) };
    Some(uid.to_string())
}

/// What [`value`] can read: plain numbers and structs of them.
///
/// # Safety
/// Any bytes have to be a valid one.
unsafe trait Plain: Copy {
    const NONE: Self;
}

// SAFETY: a number takes any bytes.
unsafe impl Plain for u32 {
    const NONE: Self = 0;
}

// SAFETY: likewise.
unsafe impl Plain for f32 {
    const NONE: Self = 0.0;
}

// SAFETY: likewise.
unsafe impl Plain for f64 {
    const NONE: Self = 0.0;
}

// SAFETY: numbers alone.
unsafe impl Plain for AudioStreamBasicDescription {
    const NONE: Self = AudioStreamBasicDescription {
        mSampleRate: 0.0,
        mFormatID: 0,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 0,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 0,
        mBitsPerChannel: 0,
        mReserved: 0,
    };
}

/// `object`'s property at `address`, if it has one of just that size.
fn value<T: Plain>(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> Option<T> {
    let mut value = T::NONE;
    // SAFETY: `value` is live, of that many bytes, and any bytes are a valid one ([`Plain`]).
    let written = unsafe {
        read(
            object,
            address,
            NonNull::from(&mut value).cast(),
            size_of::<T>(),
        )
    };
    (written == Some(size_of::<T>())).then_some(value)
}

/// The objects `object` lists as its property `selector`.
pub(crate) fn listed(object: AudioObjectID, selector: AudioObjectPropertySelector) -> Vec<u32> {
    ids(object, &address(selector, kAudioObjectPropertyScopeGlobal))
}

/// `object`'s property `selector`, a whole number.
pub(crate) fn number(object: AudioObjectID, selector: AudioObjectPropertySelector) -> Option<u32> {
    value(object, &address(selector, kAudioObjectPropertyScopeGlobal))
}

/// How many samples a second `device` runs at.
pub(crate) fn rate(device: AudioObjectID) -> Option<f64> {
    let selector = kAudioDevicePropertyNominalSampleRate;
    value(device, &address(selector, kAudioObjectPropertyScopeGlobal))
}

/// The form of the sound `object` has as its property `selector`.
pub(crate) fn format(
    object: AudioObjectID,
    selector: AudioObjectPropertySelector,
) -> Option<AudioStreamBasicDescription> {
    value(object, &address(selector, kAudioObjectPropertyScopeGlobal))
}

/// Whether nothing is to be heard from the output `device`: muted, or turned all the way down.
/// `false` where it doesn't say.
pub(crate) fn is_off(device: AudioObjectID) -> bool {
    let output = |selector| address(selector, kAudioObjectPropertyScopeOutput);
    let muted: Option<u32> = value(device, &output(kAudioDevicePropertyMute));
    // Most devices have one volume for all channels, some only one for each.
    let volumes = [kAudioObjectPropertyElementMain, 1, 2].map(|channel| {
        let of_channel = AudioObjectPropertyAddress {
            mElement: channel,
            ..output(kAudioDevicePropertyVolumeScalar)
        };
        value(device, &of_channel)
    });
    silent(muted, volumes)
}

/// `volumes` from 0 to 1, as far as there are any.
fn silent(muted: Option<u32>, volumes: [Option<f32>; 3]) -> bool {
    let mut volumes = volumes.into_iter().flatten().peekable();
    let has_any = volumes.peek().is_some();
    muted.is_some_and(|muted| muted != 0) || has_any && volumes.all(|volume| volume <= 0.0)
}

fn address(
    selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope,
) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// How many bytes `object`'s property at `address` takes now; `None` if it has none
/// such, or is gone.
fn size(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> Option<usize> {
    let mut bytes = 0u32;
    // SAFETY: `address` and `bytes` are live for the call, and there is no qualifier
    // (null, of size 0).
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(address),
            0,
            ptr::null(),
            NonNull::from(&mut bytes),
        )
    };
    (status == 0).then_some(bytes as usize)
}

/// Reads `object`'s property at `address` into `into`, and says how many bytes were
/// written; `None` if CoreAudio refuses (no such property, the object gone, or `bytes`
/// too few for it).
///
/// # Safety
/// `into` must be valid for writes of `bytes` bytes.
unsafe fn read(
    object: AudioObjectID,
    address: &AudioObjectPropertyAddress,
    into: NonNull<c_void>,
    bytes: usize,
) -> Option<usize> {
    let mut bytes = u32::try_from(bytes).ok()?;
    // SAFETY: `address` and `bytes` are live for the call, there is no qualifier, and
    // CoreAudio writes at most `bytes` bytes to `into`, which the caller vouches for;
    // it sets `bytes` to what it wrote.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(address),
            0,
            ptr::null(),
            NonNull::from(&mut bytes),
            into,
        )
    };
    (status == 0).then_some(bytes as usize)
}

#[cfg(test)]
mod tests {
    use objc2_core_audio::kAudioDeviceTransportTypeUSB;

    use super::*;

    #[test]
    fn bluetooth_and_built_in_devices_are_told_from_the_rest() {
        for (kind, connection) in [
            (kAudioDeviceTransportTypeBuiltIn, DeviceConnection::BuiltIn),
            (
                kAudioDeviceTransportTypeBluetooth,
                DeviceConnection::Bluetooth,
            ),
            (
                kAudioDeviceTransportTypeBluetoothLE,
                DeviceConnection::Bluetooth,
            ),
            (kAudioDeviceTransportTypeUSB, DeviceConnection::Other),
            (0, DeviceConnection::Other),
        ] {
            assert_eq!(connected_by(kind), connection, "{kind:#x}");
        }
    }

    #[test]
    fn only_the_macs_own_socket_is_surely_headphones() {
        let (speaker, headphones) = (Some(0x6973_706B), Some(0x6864_706E));
        let built_in = DeviceConnection::BuiltIn;
        assert_eq!(comes_out(built_in, headphones), PlaysOn::Headphones);
        assert_eq!(comes_out(built_in, speaker), PlaysOn::Speakers);
        assert_eq!(comes_out(built_in, None), PlaysOn::NotKnown);
        assert_eq!(comes_out(built_in, Some(1)), PlaysOn::NotKnown);
        for connection in [DeviceConnection::Bluetooth, DeviceConnection::Other] {
            for source in [speaker, headphones, None] {
                assert_eq!(comes_out(connection, source), PlaysOn::NotKnown);
            }
        }
    }

    #[test]
    fn an_output_is_off_when_its_muted_or_all_of_it_turned_down() {
        for (muted, volumes, off) in [
            (Some(0), [Some(0.5), None, None], false),
            (Some(1), [Some(0.5), None, None], true),
            (Some(0), [Some(0.0), None, None], true),
            (None, [None, Some(0.0), Some(0.2)], false),
            (None, [None, Some(0.0), Some(0.0)], true),
            // Sound over HDMI often has neither.
            (None, [None; 3], false),
        ] {
            assert_eq!(silent(muted, volumes), off, "{muted:?} {volumes:?}");
        }
    }

    /// What is read on this machine, and how long a reading takes: what
    /// [`crate::playout::POLL`] costs. Reads the real devices' properties (never opens
    /// them: see the module's notes), so it's run by hand:
    /// `cargo test -p yapp-media-livekit --lib reading_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads this machine's real devices; run by hand"]
    fn reading_cost() {
        let first = outputs();
        let mut times = Vec::new();
        for _ in 0..200 {
            let at = std::time::Instant::now();
            let _ = outputs();
            times.push(at.elapsed());
        }
        times.sort();
        // Not the outputs themselves: a headset's UID holds its hardware address.
        let shapes: Vec<_> = first.iter().map(|o| o.shape).collect();
        println!(
            "{} with an output: {shapes:?}; a reading takes {:?} (median of 200, {:?}–{:?})",
            first.len(),
            times[100],
            times[0],
            times[199]
        );
        assert!(!first.is_empty(), "a Mac has speakers");
        let mut names: Vec<_> = first.iter().map(|o| o.device.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), first.len(), "each under a name of its own");
        assert!(names.iter().all(|name| !name.is_empty()));
        assert_eq!(outputs(), first, "the same names at every reading");
    }
}
