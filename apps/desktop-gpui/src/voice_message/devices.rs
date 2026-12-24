//! The microphone and speakers a voice message uses: those picked in Settings › Voice,
//! opened as "Test my mic" opens them, or in a debug build the pretend ones.

use yapp_client_core::ClientHandle;
use yapp_client_core::call::VoiceSetup;
use yapp_media_livekit::capture::{Permission, microphone};

#[cfg(any(test, debug_assertions))]
use super::pretend::Pretend;
use crate::mic_test::streams::{self, Stream};
use crate::real_devices;

/// Which devices to open, and how the microphone is cleaned up.
#[derive(Debug, Clone)]
pub(super) struct Devices {
    pub(super) picked: streams::Devices,
    pub(super) setup: VoiceSetup,
}

/// Whether the system lets us have the microphone, without asking.
pub(super) fn permission() -> Permission {
    #[cfg(any(test, debug_assertions))]
    if let Some(pretend) = Pretend::wanted() {
        return pretend.permission();
    }
    match real_devices::allowed() {
        true => microphone::permission(),
        false => Permission::Denied,
    }
}

/// Have the system ask the person for it: [`permission`] has their answer.
pub(super) fn ask() {
    #[cfg(any(test, debug_assertions))]
    if let Some(pretend) = Pretend::wanted() {
        return pretend.ask();
    }
    if real_devices::allowed() {
        microphone::ask();
    }
}

impl Devices {
    /// As chosen in Settings now.
    pub(super) fn chosen(client: &ClientHandle) -> Devices {
        let devices = client.audio_devices();
        Devices {
            picked: streams::Devices::named(
                crate::settings::device_to_open(&devices.input),
                crate::settings::device_to_open(&devices.output),
            ),
            setup: client.voice_setup(),
        }
    }

    /// Opens the microphone. `heard` makes what takes its sound, given how it's cleaned up
    /// there and its rate: blocks of interleaved frames, and how many channels they have.
    pub(super) fn open_microphone<F>(
        &self,
        heard: impl FnOnce(VoiceSetup, u32) -> Result<F, String>,
    ) -> Result<Stream, String>
    where
        F: FnMut(&[f32], usize) + Send + 'static,
    {
        let microphone = self.picked.microphone()?;
        microphone.open_input(heard(microphone.setup_there(self.setup), microphone.rate)?)
    }

    /// Opens the speakers. `fill` makes what fills each block they play, given their
    /// rate.
    pub(super) fn open_speakers<F>(
        &self,
        fill: impl FnOnce(u32) -> Result<F, String>,
    ) -> Result<Stream, String>
    where
        F: FnMut(&mut [f32], usize) + Send + 'static,
    {
        let speakers = self.picked.speakers()?;
        speakers.open_output(fill(speakers.rate)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Even past the pretend ones there's nothing real to look at or to ask.
    #[test]
    fn tests_cant_see_or_ask_for_the_real_permission() {
        microphone::ask();
        assert_eq!(microphone::permission(), Permission::Denied);
    }
}
