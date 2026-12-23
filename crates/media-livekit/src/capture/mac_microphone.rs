//! What macOS says about the microphone, through AVFoundation, as `mac_camera.rs` asks
//! about the camera. The question needs `NSMicrophoneUsageDescription` in Info.plist and,
//! under the hardened runtime, the `com.apple.security.device.audio-input` entitlement:
//! both are in `packaging/macos/`.
#![allow(unsafe_code)] // Objective-C APIs; each block says why it is sound.

use std::sync::OnceLock;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_av_foundation::{AVCaptureDevice, AVMediaTypeAudio};

use super::Permission;
use super::mac_camera::permission_from;

/// What the person answered, from the moment they did.
static ANSWER: OnceLock<bool> = OnceLock::new();

pub(super) fn permission() -> Permission {
    // SAFETY: reading an immutable framework constant.
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return Permission::Denied;
    };
    // SAFETY: reads the status; never prompts.
    let status =
        permission_from(unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) });
    match (status, ANSWER.get()) {
        (Permission::NotAsked, Some(true)) => Permission::Granted,
        (Permission::NotAsked, Some(false)) => Permission::Denied,
        _ => status,
    }
}

pub(super) fn ask() {
    // SAFETY: reading an immutable framework constant.
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return;
    };
    let answered = RcBlock::new(|granted: Bool| {
        let _ = ANSWER.set(granted.as_bool());
    });
    // SAFETY: the audio media type and a block that only sets a static; the handler runs
    // on a queue of AVFoundation's, once.
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &answered) };
}
