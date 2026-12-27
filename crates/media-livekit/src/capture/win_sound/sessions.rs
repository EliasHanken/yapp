//! Which programs have opened a sound: Windows' audio sessions, as in its volume mixer.
#![allow(unsafe_code)] // Win32 and COM; each block says why it is sound.

use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{Interface, Result};

use super::programs::Session;
use crate::capture::win_com::Com;

/// Every sound that a program has open now, on any output: a program may play on another than
/// the computer's own. Nothing is captured, and no window or title is looked at.
pub(super) fn open_now() -> Result<Vec<Session>> {
    // Left last, once everything that came through it is let go of.
    let _com = Com::enter();
    // SAFETY: COM is there on this thread as long as `_com`. Both only read a list, whose places
    // are asked for up to its own count.
    let outputs: Vec<IMMDevice> = unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let all = 0..outputs.GetCount()?;
        all.filter_map(|i| outputs.Item(i).ok()).collect()
    };
    let mut open = Vec::new();
    for output in &outputs {
        // One that was unplugged meanwhile has none.
        match open_on(output) {
            Ok(sessions) => open.extend(sessions),
            Err(e) => tracing::warn!("an output didn't say which programs play on it: {e}"),
        }
    }
    Ok(open)
}

fn open_on(output: &IMMDevice) -> Result<Vec<Session>> {
    // SAFETY: as in `open_now`, whose COM is still there. A session that went meanwhile gives an
    // error, and is left out.
    unsafe {
        let manager: IAudioSessionManager2 = output.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        let all = 0..sessions.GetCount()?;
        let open = all.filter_map(|i| about(&sessions.GetSession(i).ok()?.cast().ok()?));
        Ok(open.collect())
    }
}

/// Whose it is, unless its sound was closed or it's for Windows' own pings.
fn about(session: &IAudioSessionControl2) -> Option<Session> {
    // SAFETY: three getters of a session that `open_on` holds.
    unsafe {
        let state = session.GetState().ok()?;
        let open = state != AudioSessionStateExpired && session.IsSystemSoundsSession() != S_OK;
        open.then_some(Session {
            process: session.GetProcessId().ok()?,
            plays: state == AudioSessionStateActive,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With a sound card or without one, as on GitHub's Windows. Whose they are is nobody's
    /// business here.
    #[test]
    fn asking_which_programs_have_a_sound_open_is_answered() {
        let open = open_now().expect("Windows' list of outputs");
        assert!(open.iter().all(|session| session.process != 0));
    }
}
