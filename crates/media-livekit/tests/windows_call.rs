//! Windows turns every other program down while a program has a stream that counts as a call
//! (its "default ducking experience"): music and videos went silent while you were in YAPP
//! (issue #881). That's how a stream is opened on the default device *for calls*, and it holds
//! for everything the program plays from then on. Our webrtc-sys names that same device from
//! the list instead (`AdmProxy`, third_party/README.md), which Windows doesn't count.
//!
//! This asks Windows itself, with the real speakers and nothing to hear, so it's run by hand:
//! `cargo test -p yapp-media-livekit --test media_livekit windows_call:: -- --ignored --nocapture`.
//! It opens no microphone. Don't start a call in another program meanwhile: that counts too.
#![cfg(target_os = "windows")]
#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use livekit::prelude::PlatformAudio;
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use windows::Win32::Media::Audio::{
    IAudioSessionManager2, IAudioVolumeDuckNotification, IAudioVolumeDuckNotification_Impl,
    IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{PCWSTR, Result, implement};

/// Counts the calls Windows says began.
#[implement(IAudioVolumeDuckNotification)]
struct CallsBegun(Arc<AtomicUsize>);

impl IAudioVolumeDuckNotification_Impl for CallsBegun_Impl {
    fn OnVolumeDuckNotification(&self, _session: &PCWSTR, _calls: u32) -> Result<()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn OnVolumeUnduckNotification(&self, _session: &PCWSTR) -> Result<()> {
        Ok(())
    }
}

/// Windows says it within a few milliseconds of the stream's start.
const TOLD: Duration = Duration::from_millis(700);

#[test]
#[ignore = "opens this computer's real speakers (silently); run by hand"]
fn what_a_call_plays_does_not_turn_other_programs_down() {
    let begun = Arc::new(AtomicUsize::new(0));
    // SAFETY: plain COM calls on this thread, with values that outlive them.
    let (manager, listener) = unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let usual = devices.GetDefaultAudioEndpoint(eRender, eConsole).unwrap();
        let manager: IAudioSessionManager2 = usual.Activate(CLSCTX_ALL, None).unwrap();
        let listener: IAudioVolumeDuckNotification = CallsBegun(begun.clone()).into();
        // No session named: of any program's calls.
        manager
            .RegisterDuckNotification(PCWSTR::null(), &listener)
            .unwrap();
        (manager, listener)
    };

    let _platform = PlatformAudio::new().unwrap();
    let runtime = LkRuntime::instance();
    let sound = runtime.pc_factory();
    let before = begun.load(Ordering::SeqCst);
    // Twice: a call that ended is followed by another.
    for _ in 0..2 {
        assert!(sound.init_playout(), "the speakers open");
        assert!(sound.start_playout(), "and play");
        std::thread::sleep(TOLD);
        assert!(sound.playout_is_initialized(), "they still do");
        assert!(sound.stop_playout());
    }
    let after = begun.load(Ordering::SeqCst);
    // SAFETY: the listener that was registered above.
    unsafe { manager.UnregisterDuckNotification(&listener).unwrap() };
    assert_eq!(after, before, "Windows took what we play for a call");
}
