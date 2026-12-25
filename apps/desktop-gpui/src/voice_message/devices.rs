//! The microphone and speakers a voice message uses, and a sound when you're alone in a
//! call: those picked in Settings › Voice, opened as "Test my mic" opens them, or in a
//! debug build the pretend ones.

use std::time::Duration;

use yapp_client_core::ClientHandle;
use yapp_client_core::call::NoiseSuppression;
use yapp_media_livekit::capture::{Permission, microphone};

#[cfg(any(test, debug_assertions))]
use super::pretend::{self, Pretend};
use crate::mic_test::streams::{self, Stream};

/// Which devices to open, and how the microphone is cleaned up.
#[derive(Debug, Clone)]
pub(crate) struct Devices {
    pub(crate) input: Option<String>,
    pub(crate) output: Option<String>,
    pub(crate) preset: NoiseSuppression,
    /// Nothing real is opened: generated sound stands in.
    #[cfg(any(test, debug_assertions))]
    pub(crate) pretend: Option<Pretend>,
}

/// What can take so long that it's given up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitsFor {
    /// The microphone to open and the recording to go on, and to finish.
    Recording,
    /// Anything from an open microphone, even silence.
    FirstSound,
    /// The microphone to close.
    Closing,
    /// The speakers to open and take sound.
    Speakers,
    /// What plays to get to its end.
    End,
}

/// An open device: closed when it's dropped.
pub(crate) enum Open {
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
    pub(crate) fn is_broken(&self) -> bool {
        match self {
            Open::Real(stream) => stream.is_broken(),
            #[cfg(any(test, debug_assertions))]
            Open::Pretend(running) => running.is_broken(),
        }
    }
}

impl Devices {
    /// Whether nothing real is opened.
    pub(crate) fn is_pretend(&self) -> bool {
        #[cfg(any(test, debug_assertions))]
        return self.pretend.is_some();
        #[cfg(not(any(test, debug_assertions)))]
        false
    }

    /// As chosen in Settings now.
    pub(crate) fn chosen(client: &ClientHandle) -> Devices {
        let devices = client.audio_devices();
        Devices {
            input: crate::settings::device_to_open(&devices.input),
            output: crate::settings::device_to_open(&devices.output),
            preset: client.noise_suppression(),
            #[cfg(any(test, debug_assertions))]
            pretend: Pretend::wanted(),
        }
    }

    /// How long to wait for `what` before it's given up: for `limit`. In tests only what
    /// never comes on purpose is given up. A slow machine may leave any other alone for
    /// longer than that, and nothing is wrong with it.
    pub(crate) fn patience(
        &self,
        #[cfg_attr(not(test), expect(unused_variables))] what: WaitsFor,
        limit: Duration,
    ) -> Duration {
        #[cfg(test)]
        if self
            .pretend
            .is_some_and(|pretend| !pretend.never_gives(what))
        {
            return Duration::MAX;
        }
        limit
    }

    /// Opens the microphone. `heard` makes what takes its sound, given its rate: blocks
    /// of interleaved frames, and how many channels they have.
    pub(super) fn open_microphone<F>(
        &self,
        heard: impl FnOnce(u32) -> Result<F, String>,
    ) -> Result<Open, String>
    where
        F: FnMut(&[f32], usize) + Send + 'static,
    {
        #[cfg(any(test, debug_assertions))]
        if let Some(pretend) = self.pretend {
            let heard = heard(pretend::RATE)?;
            return pretend.open_microphone(heard).map(Open::Pretend);
        }
        let picked = streams::input(self.input.as_deref())?;
        let heard = heard(picked.rate)?;
        picked.open_input(heard).map(Open::Real)
    }

    /// Opens the speakers. `fill` makes what fills each block they play, given their
    /// rate.
    pub(crate) fn open_speakers<F>(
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
