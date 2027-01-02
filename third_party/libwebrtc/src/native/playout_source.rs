// Copyright 2026 LiveKit, Inc.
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

//! A sound of the application's own, in the mix that is played: with everyone's tracks,
//! on the same device, and in the echo canceller's reference, which is the mix. What the
//! microphone captures doesn't get it. For short sounds during a call.

use cxx::{SharedPtr, UniquePtr};
pub use webrtc_sys::playout_source::PlayoutSource;
use webrtc_sys::playout_processing::{
    ffi as sys_pp, PlayoutProcessor, PlayoutProcessorWrapper,
};
use webrtc_sys::playout_source::{ffi as sys_ps, PlayoutSourceWrapper};

/// A factory's place for a sound of one's own. Holds at most one [`PlayoutSource`];
/// empty, what is played is as it is without it.
#[derive(Clone)]
pub struct PlayoutSourceSlot {
    sys_handle: SharedPtr<sys_ps::PlayoutSourceSlot>,
}

impl PlayoutSourceSlot {
    pub(crate) fn new(sys_handle: SharedPtr<sys_ps::PlayoutSourceSlot>) -> Self {
        Self { sys_handle }
    }

    /// Plays `source` from the next frame, in place of any before it, until
    /// [`Self::clear`]. False, and nothing plays, if no track is being received: libwebrtc
    /// plays only while one is. If the last one ends meanwhile, `source` goes with it.
    #[must_use = "nothing plays while no track is received"]
    pub fn set(&self, source: Box<dyn PlayoutSource>) -> bool {
        self.sys_handle.set(Box::new(PlayoutSourceWrapper::new(source)))
    }

    /// Ends it: the source is dropped, on this thread. Waits for a frame in progress, so
    /// never call it from [`PlayoutSource::fill`].
    pub fn clear(&self) {
        self.sys_handle.clear();
    }
}

/// The mixer a factory plays through, by itself: to look at what a slot puts in the mix
/// without a connection or a device.
pub struct PlayoutMix {
    sys_handle: UniquePtr<sys_ps::PlayoutMix>,
}

impl Default for PlayoutMix {
    fn default() -> Self {
        Self { sys_handle: sys_ps::create_playout_mix() }
    }
}

impl PlayoutMix {
    pub fn playout_source(&self) -> PlayoutSourceSlot {
        PlayoutSourceSlot::new(self.sys_handle.playout_source())
    }

    /// Whether someone is received, here someone silent. No one is at first.
    pub fn set_received(&self, received: bool) {
        self.sys_handle.set_received(received);
    }

    /// Someone more is received, who says what `voice` gives, through `processor` as a
    /// track's would go ([`super::playout_processing`]).
    pub fn add_voice(&self, voice: Box<dyn PlayoutSource>, processor: Box<dyn PlayoutProcessor>) {
        self.sys_handle.add_voice(
            Box::new(PlayoutSourceWrapper::new(voice)),
            sys_pp::new_playout_processor_sink(Box::new(PlayoutProcessorWrapper::new(processor))),
        );
    }

    /// The next 10 ms, channels interleaved.
    pub fn mix(&self, num_channels: usize) -> Vec<i16> {
        self.sys_handle.mix(num_channels)
    }
}
