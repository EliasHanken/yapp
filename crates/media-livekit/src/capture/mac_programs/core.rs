//! Core Audio itself, for [`Mac`]: each call as thin as can be, for no test can run it. All that
//! is unsafe about the sound of a program is here, in [`super::places`], and in
//! `crate::core_audio`, which reads properties.
//!
//! Only `ScreenSource::programs` and a capture that begins get here, both from the person's own
//! press.
#![allow(unsafe_code)] // Core Audio's C API; each block says why it is sound.

use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicUsize, Ordering};

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::NSObjectProtocol;
use objc2::{AllocAnyThread, ClassType, msg_send, sel};
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};
use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart,
    AudioDeviceStop, AudioHardwareCreateAggregateDevice, AudioHardwareDestroyAggregateDevice,
    AudioObjectID, CATapDescription, CATapMuteBehavior, kAudioAggregateDeviceIsPrivateKey,
    kAudioAggregateDeviceNameKey, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyProcessObjectList,
    kAudioProcessPropertyIsRunningOutput, kAudioProcessPropertyPID,
    kAudioSubTapDriftCompensationKey, kAudioSubTapUIDKey, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioTimeStamp};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSBundle, NSNumber, NSString};

use super::places::Places;
use super::whose::{App, same_place};
use super::{About, Hear, Mac, Object, Open, Output, Part, Process, Refused, Tapped};
use crate::core_audio::{self, SYSTEM};
use crate::devices::CARRIES_A_PROGRAM;

/// The Mac this runs on.
pub(super) struct CoreAudio;

/// Reads a device: Core Audio's word for it, and the key by which [`hears`] finds who hears.
pub(super) struct Reader {
    id: AudioDeviceIOProcID,
    key: usize,
}

/// Who hears each reader, to be found without a lock. Core Audio is given only the key, never a
/// pointer: a last call that comes late finds nobody here, whatever was let go of. There is one
/// reader at a time, and for a moment two when the person shares another program.
static HEARING: Places<Hear, 8> = Places::new();

/// Counts devices, which need names of their own.
static MADE: AtomicUsize = AtomicUsize::new(1);

/// How many parts of a piece are looked at: a tap gives left and right, in one or in two.
const PARTS: usize = 8;

impl Mac for CoreAudio {
    type Plan = Retained<CATapDescription>;
    type Reader = Reader;

    fn us(&self) -> i32 {
        std::process::id().cast_signed()
    }

    fn processes(&self) -> Vec<Process> {
        let objects = core_audio::listed(SYSTEM, kAudioHardwarePropertyProcessObjectList);
        let pid = |object| core_audio::number(object, kAudioProcessPropertyPID);
        let known = |object| {
            let pid = pid(object)?.cast_signed();
            Some(Process { object, pid })
        };
        objects.into_iter().filter_map(known).collect()
    }

    fn plays(&self, process: Object) -> bool {
        core_audio::number(process, kAudioProcessPropertyIsRunningOutput).is_some_and(|on| on != 0)
    }

    fn about(&self, pid: i32) -> About {
        autoreleasepool(|_| About {
            file: file_of(pid),
            ..app_with(pid).map_or_else(About::default, |app| About {
                file: None,
                is_app: app.activationPolicy() == NSApplicationActivationPolicy::Regular,
                bundle: app.bundleIdentifier().map(|id| id.to_string()),
            })
        })
    }

    fn bundle_at(&self, path: &str) -> Option<String> {
        // A bundle once asked about is kept by the system, though it may be gone since.
        if !Path::new(path).exists() {
            return None;
        }
        autoreleasepool(|_| {
            let bundle = NSBundle::bundleWithPath(&NSString::from_str(path))?;
            Some(bundle.bundleIdentifier()?.to_string())
        })
    }

    /// Asks about that one app, never which are open.
    fn open(&self, app: &App) -> Option<Open> {
        autoreleasepool(|_| {
            let running = match app {
                App::Alone(pid) => app_with(*pid)?,
                App::Bundle(path) => {
                    let id = NSBundle::bundleWithPath(&NSString::from_str(path))?;
                    let id = id.bundleIdentifier()?;
                    let all = NSRunningApplication::runningApplicationsWithBundleIdentifier(&id);
                    let all: Vec<_> = all.iter().filter(|app| !app.isTerminated()).collect();
                    // Two copies of it may be open. One alone is it, though the system may name
                    // its place otherwise: some of Apple's apps have two.
                    if let [app] = &all[..] {
                        return Some(described_app(app));
                    }
                    let here = |app: &Retained<NSRunningApplication>| {
                        let at = app.bundleURL().and_then(|url| url.path());
                        at.is_some_and(|at| same_place(&at.to_string(), path))
                    };
                    all.into_iter().find(here)?
                }
            };
            Some(described_app(&running))
        })
    }

    fn output(&self) -> Option<Output> {
        let device = core_audio::number(SYSTEM, kAudioHardwarePropertyDefaultOutputDevice)?;
        Some(Output {
            device,
            rate: core_audio::rate(device)?.round() as u32,
            off: core_audio::is_off(device),
        })
    }

    /// A description, which makes nothing by itself.
    fn plan_tap(&self, processes: &[Object]) -> Result<Self::Plan, Refused> {
        // The function came with macOS 14.2, and the class before it.
        create_tap()?;
        autoreleasepool(|_| {
            let numbers: Vec<_> = processes.iter().map(|p| NSNumber::new_u32(*p)).collect();
            let numbers = NSArray::from_retained_slice(&numbers);
            // SAFETY: the class is there (its header says from 12.0), and takes an array of
            // numbers; the rest are plain setters.
            unsafe {
                let of = CATapDescription::initStereoMixdownOfProcesses(
                    CATapDescription::alloc(),
                    &numbers,
                );
                of.setName(&NSString::from_str(CARRIES_A_PROGRAM));
                of.setPrivate(true);
                of.setMuteBehavior(CATapMuteBehavior::Unmuted);
                Ok(of)
            }
        })
    }

    fn goes_by_bundle(&self, plan: &Self::Plan) -> Option<bool> {
        if plan.respondsToSelector(sel!(isProcessRestoreEnabled)) {
            // SAFETY: a plain getter, which this macOS has.
            return Some(unsafe { plan.isProcessRestoreEnabled() });
        }
        // There is something to set, and no way to see that it is: as if it did.
        plan.respondsToSelector(sel!(setProcessRestoreEnabled:))
            .then_some(true)
    }

    fn only_these(&self, plan: &mut Self::Plan) {
        if plan.respondsToSelector(sel!(setProcessRestoreEnabled:)) {
            // SAFETY: a plain setter, which this macOS has.
            unsafe { plan.setProcessRestoreEnabled(false) };
        }
    }

    fn make_tap(&self, plan: Self::Plan) -> Result<Tapped, Refused> {
        let create = create_tap()?;
        autoreleasepool(|_| {
            // SAFETY: a plain getter.
            let uid = unsafe { plan.UUID() }.UUIDString().to_string();
            let mut tap: AudioObjectID = 0;
            // SAFETY: the function of that name takes a description and where to put the tap's
            // number, and answers with a status (AudioHardwareTapping.h). Both live for the call.
            let status = unsafe {
                let create: unsafe extern "C-unwind" fn(
                    *const CATapDescription,
                    *mut AudioObjectID,
                ) -> i32 = std::mem::transmute(create.as_ptr());
                create(Retained::as_ptr(&plan), &mut tap)
            };
            done(THE_TAP, status)?;
            Ok(Tapped { tap, uid })
        })
    }

    fn drop_tap(&self, tap: Object) {
        let Some(destroy) = symbol(c"AudioHardwareDestroyProcessTap") else {
            return;
        };
        // SAFETY: the function of that name takes a tap's number and answers with a status
        // (AudioHardwareTapping.h). A number that is no tap's is refused.
        let status = unsafe {
            let destroy: unsafe extern "C-unwind" fn(AudioObjectID) -> i32 =
                std::mem::transmute(destroy.as_ptr());
            destroy(tap)
        };
        let_go("letting go of the tap", status);
    }

    fn make_device(&self, tap: &Tapped) -> Result<Object, Refused> {
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let uid = format!("dev.yapp.program-sound.{}.{made}", self.us());
        let device = device_of(&uid, &tap.uid);
        let mut number: AudioObjectID = 0;
        // SAFETY: the keys are strings and each value is of the kind AudioHardware.h says for
        // its key; the number is written to a place that lives for the call.
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(device.as_opaque(), NonNull::from(&mut number))
        };
        done("a device for the tap", status)?;
        Ok(number)
    }

    fn drop_device(&self, device: Object) {
        // SAFETY: takes a number; one that is no such device's is refused.
        let status = unsafe { AudioHardwareDestroyAggregateDevice(device) };
        let_go("letting go of the tap's device", status);
    }

    fn rate(&self, device: Object, tap: Object) -> Option<u32> {
        let device = core_audio::rate(device);
        let tap = || Some(core_audio::format(tap, kAudioTapPropertyFormat)?.mSampleRate);
        // One just made may not say yet.
        let rate = device.filter(|rate| *rate > 0.0).or_else(tap)?;
        Some(rate.round() as u32)
    }

    fn read(&self, device: Object, hear: Hear) -> Result<Reader, Refused> {
        let what = "a reader for the tap";
        let key = HEARING.put(hear).ok_or(Refused { what, status: 0 })?;
        let mut id: AudioDeviceIOProcID = None;
        // SAFETY: `hears` is what the type asks for and takes its client data for a number, which
        // it is; the id is written to a place that lives for the call.
        let status = unsafe {
            AudioDeviceCreateIOProcID(
                device,
                Some(hears),
                ptr::without_provenance_mut(key),
                NonNull::from(&mut id),
            )
        };
        done(what, status)
            .inspect_err(|_| drop(HEARING.take(key)))
            .map(|()| Reader { id, key })
    }

    fn begin(&self, device: Object, reader: &Reader) -> Result<(), Refused> {
        // SAFETY: a device and the id it gave for our reader.
        let status = unsafe { AudioDeviceStart(device, reader.id) };
        done("starting the tap", status)
    }

    fn end(&self, device: Object, reader: Reader) {
        // SAFETY: a device and the id it gave for our reader, which is used no more after this.
        // One that never started is refused, and that's fine.
        let (_, forgotten) = unsafe {
            (
                AudioDeviceStop(device, reader.id),
                AudioDeviceDestroyIOProcID(device, reader.id),
            )
        };
        // Here, and not on Core Audio's thread, goes all it had.
        drop(HEARING.take(reader.key));
        let_go("letting go of the tap's reader", forgotten);
    }
}

/// Core Audio calls it with each piece, on a thread of its own that must never be held up:
/// nothing here waits, allocates or frees, nor does a [`Hear`].
///
/// # Safety
/// `input` is a valid list of buffers for as long as the call takes, as Core Audio promises an
/// `AudioDeviceIOProc`.
unsafe extern "C-unwind" fn hears(
    _device: AudioObjectID,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    _input_time: NonNull<AudioTimeStamp>,
    _output: NonNull<AudioBufferList>,
    _output_time: NonNull<AudioTimeStamp>,
    key: *mut c_void,
) -> i32 {
    HEARING.with(key.addr(), |hear| {
        // SAFETY: a list of `mNumberBuffers` buffers, the first of which is where the struct has
        // it and the others behind it (CoreAudioBaseTypes.h).
        let buffers = unsafe {
            let count = (*input.as_ptr()).mNumberBuffers as usize;
            let first = (&raw const (*input.as_ptr()).mBuffers).cast::<AudioBuffer>();
            std::slice::from_raw_parts(first, count)
        };
        let mut parts = [Part::NONE; PARTS];
        let mut count = 0;
        for (place, part) in parts.iter_mut().zip(buffers.iter().filter_map(part)) {
            *place = part;
            count += 1;
        }
        if count > 0 {
            hear(&parts[..count]);
        }
    });
    0
}

/// What a buffer holds. A device gives its readers 32-bit numbers with a fraction, whatever its
/// hardware takes (AudioHardware.h on `AudioDeviceIOProc`).
fn part(buffer: &AudioBuffer) -> Option<Part<'_>> {
    let samples = buffer.mData.cast::<f32>().cast_const();
    if samples.is_null() || !samples.is_aligned() {
        return None;
    }
    let count = buffer.mDataByteSize as usize / size_of::<f32>();
    Some(Part {
        channels: buffer.mNumberChannels as usize,
        // SAFETY: the buffer has that many bytes there, valid while it is, and any four bytes
        // are such a number.
        samples: unsafe { std::slice::from_raw_parts(samples, count) },
    })
}

type Described = CFDictionary<CFString, CFType>;

/// Yes or no, as AudioHardware.h has it for each key here that takes one: a number.
fn number(yes: bool) -> CFRetained<CFNumber> {
    CFNumber::new_i32(yes.into())
}

/// What a device is told of the tap `uid` that it carries.
fn tap_in_a_device(uid: &str) -> CFRetained<Described> {
    described(&[
        (kAudioSubTapUIDKey, &CFString::from_str(uid)),
        // The tap and the device have clocks of their own.
        (kAudioSubTapDriftCompensationKey, &number(true)),
    ])
}

/// The device that carries the tap `tap_uid`, as macOS is told to make it.
fn device_of(uid: &str, tap_uid: &str) -> CFRetained<Described> {
    let taps = CFArray::from_objects(&[&*tap_in_a_device(tap_uid)]);
    let name = CFString::from_str(CARRIES_A_PROGRAM);
    described(&[
        (kAudioAggregateDeviceNameKey, &name),
        (kAudioAggregateDeviceUIDKey, &CFString::from_str(uid)),
        (kAudioAggregateDeviceIsPrivateKey, &number(true)),
        // Starting it doesn't wait for the program to play: it may be paused.
        (kAudioAggregateDeviceTapAutoStartKey, &number(false)),
        (kAudioAggregateDeviceTapListKey, &taps),
    ])
}

/// A dictionary as `AudioHardwareCreateAggregateDevice` takes it.
fn described(all: &[(&CStr, &CFType)]) -> CFRetained<Described> {
    let keys: Vec<_> = all
        .iter()
        .map(|(key, _)| CFString::from_str(&key.to_string_lossy()))
        .collect();
    let keys: Vec<&CFString> = keys.iter().map(|key| &**key).collect();
    let values: Vec<&CFType> = all.iter().map(|(_, value)| *value).collect();
    CFDictionary::from_slices(&keys, &values)
}

fn done(what: &'static str, status: i32) -> Result<(), Refused> {
    match status {
        0 => Ok(()),
        status => Err(Refused { what, status }),
    }
}

/// Nothing more can be done about it, and the system lets go of all of it when the app ends.
fn let_go(what: &'static str, status: i32) {
    if let Err(e) = done(what, status) {
        tracing::warn!("{e}");
    }
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    /// libproc.h, in the system's own library.
    fn proc_pidpath(pid: i32, buffer: *mut c_void, bytes: u32) -> i32;
}

/// `RTLD_DEFAULT`: every library loaded, Core Audio among them.
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

/// A function of the system's, if this macOS has it. Named directly it would be linked, and the
/// app wouldn't start on a macOS without it: taps came with 14.2, and Info.plist allows 11.
fn symbol(name: &CStr) -> Option<NonNull<c_void>> {
    // SAFETY: `dlsym` with a C string that lives for the call.
    NonNull::new(unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) })
}

const THE_TAP: &str = "the tap";

/// The function that makes a tap, if this macOS has it.
fn create_tap() -> Result<NonNull<c_void>, Refused> {
    let status = 0;
    symbol(c"AudioHardwareCreateProcessTap").ok_or(Refused {
        what: THE_TAP,
        status,
    })
}

/// The path of what process `pid` runs, if it's there and may be known.
fn file_of(pid: i32) -> Option<String> {
    /// `PROC_PIDPATHINFO_MAXSIZE`.
    const LONGEST: usize = 4096;
    let mut path = vec![0u8; LONGEST];
    // SAFETY: a buffer of as many bytes as it's told, of plain numbers.
    let length = unsafe { proc_pidpath(pid, path.as_mut_ptr().cast(), LONGEST as u32) };
    path.truncate(usize::try_from(length).ok().filter(|length| *length > 0)?);
    String::from_utf8(path).ok()
}

fn described_app(app: &NSRunningApplication) -> Open {
    let name = app.localizedName().map(|name| name.to_string());
    Open { name }
}

/// The app that process `pid` is, if it's one to the system.
fn app_with(pid: i32) -> Option<Retained<NSRunningApplication>> {
    // SAFETY: a class method that takes a process's number (`pid_t`, 32 bits) and returns an app
    // or nil. The binding has it only with one more library.
    unsafe {
        msg_send![NSRunningApplication::class(), runningApplicationWithProcessIdentifier: pid]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Describing a tap makes none, and asks the Mac nothing about its programs: it's of none.
    #[test]
    fn on_this_macos_a_tap_can_be_kept_to_its_processes() {
        let mut plan = CoreAudio.plan_tap(&[]).expect("macOS 14.2 or later");
        let before = CoreAudio.goes_by_bundle(&plan);
        CoreAudio.only_these(&mut plan);
        // Before macOS 26 there is nothing to turn off.
        assert_eq!(CoreAudio.goes_by_bundle(&plan), before.map(|_| false));
    }

    /// AudioHardware.h says for each of these that its value is a `CFNumber`.
    #[test]
    fn whats_on_or_off_about_the_device_is_told_as_a_number() {
        let number = |of: &Described, key: &CStr| {
            let key = CFString::from_str(&key.to_string_lossy());
            let value = of.get(&key).expect("said");
            value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i32)
        };
        let device = device_of("the device", "the tap");
        assert_eq!(number(&device, kAudioAggregateDeviceIsPrivateKey), Some(1));
        assert_eq!(
            number(&device, kAudioAggregateDeviceTapAutoStartKey),
            Some(0)
        );
        let of_tap = tap_in_a_device("the tap");
        assert_eq!(number(&of_tap, kAudioSubTapDriftCompensationKey), Some(1));
    }

    /// The trial looks for the device by this name, to see that others don't.
    #[test]
    fn the_trial_knows_the_devices_name() {
        let trial = include_str!("../../../examples/program_sound.rs");
        assert!(trial.contains(&format!("\"{CARRIES_A_PROGRAM}\"")));
    }
}
