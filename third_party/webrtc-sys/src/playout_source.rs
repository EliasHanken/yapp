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

//! A playout source: a sound of the application's own, mixed with everyone's tracks as
//! they are played, after their playout processors and before the speakers.

use std::panic::{self, AssertUnwindSafe};

use crate::impl_thread_safety;

#[cxx::bridge(namespace = "livekit_ffi")]
pub mod ffi {
    unsafe extern "C++" {
        include!("livekit/playout_source.h");

        type PlayoutProcessorSink = crate::playout_processing::ffi::PlayoutProcessorSink;

        type PlayoutSourceSlot;

        fn set(self: &PlayoutSourceSlot, source: Box<PlayoutSourceWrapper>) -> bool;
        fn clear(self: &PlayoutSourceSlot);

        type PlayoutMix;

        fn create_playout_mix() -> UniquePtr<PlayoutMix>;
        fn playout_source(self: &PlayoutMix) -> SharedPtr<PlayoutSourceSlot>;
        fn set_received(self: &PlayoutMix, received: bool);
        fn add_voice(
            self: &PlayoutMix,
            source: Box<PlayoutSourceWrapper>,
            processor: SharedPtr<PlayoutProcessorSink>,
        );
        fn mix(self: &PlayoutMix, num_channels: usize) -> Vec<i16>;
    }

    impl SharedPtr<PlayoutSourceSlot> {}
    impl UniquePtr<PlayoutMix> {}

    extern "Rust" {
        type PlayoutSourceWrapper;

        fn fill(self: &mut PlayoutSourceWrapper, samples: &mut [i16]) -> bool;
    }
}

impl_thread_safety!(ffi::PlayoutSourceSlot, Send + Sync);
impl_thread_safety!(ffi::PlayoutMix, Send);

/// A sound to mix into what is played. Runs on the playout thread, which is real-time:
/// `fill` must not block, and should not allocate.
pub trait PlayoutSource: Send {
    /// The next 10 ms: 480 samples at 48 kHz, mono, zeros as they come. False for
    /// silence, whatever is in `samples`; it is asked again for the frame after.
    fn fill(&mut self, samples: &mut [i16]) -> bool;
}

pub struct PlayoutSourceWrapper {
    source: Box<dyn PlayoutSource>,
    /// Set once the source panicked: from then on it is silent, since a panic must not
    /// unwind into C++.
    poisoned: bool,
}

impl PlayoutSourceWrapper {
    pub fn new(source: Box<dyn PlayoutSource>) -> Self {
        Self { source, poisoned: false }
    }

    fn fill(&mut self, samples: &mut [i16]) -> bool {
        if self.poisoned {
            return false;
        }
        let source = &mut *self.source;
        match panic::catch_unwind(AssertUnwindSafe(|| source.fill(samples))) {
            Ok(sounds) => sounds,
            Err(_) => {
                log::error!("a playout source panicked; it is silent from now on");
                self.poisoned = true;
                false
            }
        }
    }
}
