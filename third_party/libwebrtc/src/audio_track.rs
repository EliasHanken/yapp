// Copyright 2025 LiveKit, Inc.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use std::fmt::Debug;

use crate::{
    imp::audio_track as imp_at,
    media_stream_track::{media_stream_track, RtcTrackState},
};

#[derive(Clone)]
pub struct RtcAudioTrack {
    pub(crate) handle: imp_at::RtcAudioTrack,
}

impl RtcAudioTrack {
    media_stream_track!();

    /// Changes echo cancellation, noise suppression and gain control for this track
    /// while it is sent, without replacing it. A device track's processing runs in the
    /// shared audio processing module, so the last track changed decides for all.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_audio_processing_options(
        &self,
        options: crate::audio_source::AudioSourceOptions,
    ) -> Result<(), crate::RtcError> {
        self.handle.set_audio_processing_options(options)
    }

    /// Runs `processor` on this remote track's audio on its way to the mixer and the
    /// speakers, in place of any before it, until the track is dropped or
    /// [`Self::clear_playout_processor`]. Streams of the track still get the audio as
    /// received.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_playout_processor(
        &self,
        processor: Box<dyn crate::native::playout_processing::PlayoutProcessor>,
    ) {
        self.handle.set_playout_processor(processor)
    }

    /// Plays this track's audio as received again.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn clear_playout_processor(&self) {
        self.handle.clear_playout_processor()
    }

    /// YAPP patch: sends this local track in stereo while what is returned lives, whether or
    /// not the other side asks for that. For a source with two channels. Ask before the
    /// track is published: it counts from the next negotiation on.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn send_in_stereo(&self) -> crate::native::stereo::InStereo {
        crate::native::stereo::InStereo::new(self.id())
    }
}

impl Debug for RtcAudioTrack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RtcAudioTrack")
            .field("id", &self.id())
            .field("enabled", &self.enabled())
            .field("state", &self.state())
            .finish()
    }
}
