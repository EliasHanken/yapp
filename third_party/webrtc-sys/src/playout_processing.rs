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

//! A playout processor: application code that runs on every 10 ms frame of one remote
//! track, after the jitter buffer and decoding, before the mixer and the speakers.

use std::panic::{self, AssertUnwindSafe};

#[cxx::bridge(namespace = "livekit_ffi")]
pub mod ffi {
    unsafe extern "C++" {
        include!("livekit/playout_processing.h");

        type AudioTrack = crate::audio_track::ffi::AudioTrack;

        fn set_playout_processor(track: &AudioTrack, processor: Box<PlayoutProcessorWrapper>);
        fn clear_playout_processor(track: &AudioTrack);
        fn hold_unclaimed_playout();
        fn release_unclaimed_playout();
        fn unclaimed_playout_silenced() -> u64;
        fn playout_frames_mixed() -> u64;
    }

    extern "Rust" {
        type PlayoutProcessorWrapper;

        fn process(
            self: &mut PlayoutProcessorWrapper,
            sample_rate_hz: i32,
            num_channels: usize,
            samples: &mut [i16],
        );
    }
}

/// While one of these exists, only tracks with a [`PlayoutProcessor`] are played, in the
/// whole process. libwebrtc makes a source for each SSRC that arrives without having been
/// announced, and plays it though it feeds no track: that is silent, too.
#[derive(Debug)]
pub struct OnlyProcessed(());

impl OnlyProcessed {
    #[allow(clippy::new_without_default)] // It does something.
    pub fn new() -> Self {
        ffi::hold_unclaimed_playout();
        Self(())
    }

    /// The frames silenced for want of a processor since the process began.
    pub fn silenced() -> u64 {
        ffi::unclaimed_playout_silenced()
    }
}

impl Drop for OnlyProcessed {
    fn drop(&mut self) {
        ffi::release_unclaimed_playout();
    }
}

/// The 10 ms frames mixed for playing since the process began, silent ones too. It stands
/// still once the thread that plays has ended, whatever the device module says.
pub fn frames_mixed() -> u64 {
    ffi::playout_frames_mixed()
}

/// Processes a remote track's audio about to be played. Runs on the playout thread,
/// which is real-time: `process` must not block, and should not allocate.
pub trait PlayoutProcessor: Send {
    /// One 10 ms frame, in place, its channels interleaved. The rate may change from
    /// one frame to the next (the mixer picks it by who is in the call). Not called
    /// for silent frames libwebrtc skips.
    fn process(&mut self, sample_rate_hz: i32, num_channels: usize, samples: &mut [i16]);
}

pub struct PlayoutProcessorWrapper {
    processor: Box<dyn PlayoutProcessor>,
    /// Set once the processor panicked: from then on the audio plays as it is, since a
    /// panic must not unwind into C++.
    poisoned: bool,
}

impl PlayoutProcessorWrapper {
    pub fn new(processor: Box<dyn PlayoutProcessor>) -> Self {
        Self { processor, poisoned: false }
    }

    fn process(&mut self, sample_rate_hz: i32, num_channels: usize, samples: &mut [i16]) {
        if self.poisoned {
            return;
        }
        let processor = &mut *self.processor;
        let run = AssertUnwindSafe(|| processor.process(sample_rate_hz, num_channels, samples));
        if panic::catch_unwind(run).is_err() {
            log::error!("a playout processor panicked; its track now plays unprocessed");
            self.poisoned = true;
        }
    }
}
