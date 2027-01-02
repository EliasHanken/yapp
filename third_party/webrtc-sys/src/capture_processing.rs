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

//! A capture post-processor: application code that runs on every captured 10 ms frame
//! inside the audio processing module, after its echo cancellation, before encoding.

use std::panic::{self, AssertUnwindSafe};

use crate::impl_thread_safety;

#[cxx::bridge(namespace = "livekit_ffi")]
pub mod ffi {
    unsafe extern "C++" {
        include!("livekit/capture_processing.h");

        type CaptureProcessorSlot;

        fn set(self: &CaptureProcessorSlot, processor: Box<CaptureProcessorWrapper>);
        fn clear(self: &CaptureProcessorSlot);
        fn capture_frames_processed() -> u64;
        fn recorded_in_hand() -> bool;
    }

    impl SharedPtr<CaptureProcessorSlot> {}

    extern "Rust" {
        type CaptureProcessorWrapper;

        fn initialize(self: &mut CaptureProcessorWrapper, sample_rate_hz: i32, num_channels: i32);
        fn process(self: &mut CaptureProcessorWrapper, channel: usize, samples: &mut [f32]);
    }
}

impl_thread_safety!(ffi::CaptureProcessorSlot, Send + Sync);

/// Processes captured audio. Runs on the audio capture thread, which is real-time:
/// `process` must not block, and should not allocate.
pub trait CaptureProcessor: Send {
    /// The audio's format from now on; called before the first frame and whenever it
    /// changes (another microphone, say). Not on the real-time path.
    fn initialize(&mut self, sample_rate_hz: i32, num_channels: i32);

    /// One channel of one 10 ms frame, full band, in place. Samples are scaled as 16-bit
    /// PCM (-32768.0 to 32767.0), as libwebrtc's audio buffers hold them.
    fn process(&mut self, channel: usize, samples: &mut [f32]);
}

pub struct CaptureProcessorWrapper {
    processor: Box<dyn CaptureProcessor>,
    /// Set once the processor panicked: from then on the audio passes as it is, since a
    /// panic must not unwind into C++.
    poisoned: bool,
}

impl CaptureProcessorWrapper {
    pub fn new(processor: Box<dyn CaptureProcessor>) -> Self {
        Self { processor, poisoned: false }
    }

    fn initialize(&mut self, sample_rate_hz: i32, num_channels: i32) {
        self.guarded(|p| p.initialize(sample_rate_hz, num_channels));
    }

    fn process(&mut self, channel: usize, samples: &mut [f32]) {
        self.guarded(|p| p.process(channel, samples));
    }

    fn guarded(&mut self, f: impl FnOnce(&mut dyn CaptureProcessor)) {
        if self.poisoned {
            return;
        }
        let processor = &mut *self.processor;
        if panic::catch_unwind(AssertUnwindSafe(|| f(processor))).is_err() {
            log::error!("the capture processor panicked; captured audio now passes unprocessed");
            self.poisoned = true;
        }
    }
}
