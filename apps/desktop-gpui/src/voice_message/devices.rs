//! The microphone and speakers a voice message uses: those picked in Settings › Voice,
//! opened as "Test my mic" opens them, or in a debug build the pretend ones.

use yapp_client_core::ClientHandle;
use yapp_client_core::call::VoiceSetup;
use yapp_media_livekit::capture::{Permission, microphone};

#[cfg(any(test, debug_assertions))]
use super::pretend::{self, Pretend};
use crate::mic_test::streams::{self, Stream};

/// Which devices to open, and how the microphone is cleaned up.
#[derive(Debug, Clone)]
pub(super) struct Devices {
    pub(super) input: Option<String>,
    pub(super) output: Option<String>,
    pub(super) setup: VoiceSetup,
    /// Nothing real is opened: generated sound stands in.
    #[cfg(any(test, debug_assertions))]
    pub(super) pretend: Option<Pretend>,
}

/// An open device: closed when it's dropped.
pub(super) enum Open {
    Real(Stream),
    #[cfg(any(test, debug_assertions))]
    Pretend(pretend::Running),
}

/// Whether the system lets us have the microphone, without asking.
pub(super) fn permission() -> Permission {
    #[cfg(any(test, debug_assertions))]
    if let Some(pretend) = Pretend::wanted() {
        return pretend.permission();
    }
    microphone::permission()
}

/// Have the system ask the person for it: [`permission`] has their answer.
pub(super) fn ask() {
    #[cfg(any(test, debug_assertions))]
    if let Some(pretend) = Pretend::wanted() {
        return pretend.ask();
    }
    microphone::ask();
}

impl Open {
    /// It stopped by itself: unplugged, or taken away.
    pub(super) fn is_broken(&self) -> bool {
        match self {
            Open::Real(stream) => stream.is_broken(),
            #[cfg(any(test, debug_assertions))]
            Open::Pretend(running) => running.is_broken(),
        }
    }
}

impl Devices {
    /// As chosen in Settings now.
    pub(super) fn chosen(client: &ClientHandle) -> Devices {
        let devices = client.audio_devices();
        Devices {
            input: crate::settings::device_to_open(&devices.input),
            output: crate::settings::device_to_open(&devices.output),
            setup: client.voice_setup(),
            #[cfg(any(test, debug_assertions))]
            pretend: Pretend::wanted(),
        }
    }

    /// Opens the microphone. `heard` makes what takes its sound, given how it's cleaned up there and its rate: blocks
    /// of interleaved frames, and how many channels they have.
    pub(super) fn open_microphone<F>(
        &self,
        heard: impl FnOnce(VoiceSetup, u32) -> Result<F, String>,
    ) -> Result<Open, String>
    where
        F: FnMut(&[f32], usize) + Send + 'static,
    {
        #[cfg(any(test, debug_assertions))]
        if let Some(pretend) = self.pretend {
            let heard = heard(self.setup, pretend::RATE)?;
            return pretend.open_microphone(heard).map(Open::Pretend);
        }
        let picked = streams::input(self.input.as_deref())?;
        let heard = heard(picked.setup_there(self.setup), picked.rate)?;
        picked.open_input(heard).map(Open::Real)
    }

    /// Opens the speakers. `fill` makes what fills each block they play, given their
    /// rate.
    pub(super) fn open_speakers<F>(
        &self,
        fill: impl FnOnce(u32) -> Result<F, String>,
    ) -> Result<Open, String>
    where
        F: FnMut(&mut [f32], usize) + Send + 'static,
    {
        #[cfg(any(test, debug_assertions))]
        if let Some(pretend) = self.pretend {
            let fill = fill(pretend::RATE)?;
            return pretend.open_speakers(fill).map(Open::Pretend);
        }
        let picked = streams::output(self.output.as_deref())?;
        let fill = fill(picked.rate)?;
        picked.open_output(fill).map(Open::Real)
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
