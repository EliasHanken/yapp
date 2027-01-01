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

//! Application processing of captured audio, inside libwebrtc's audio processing module:
//! after echo cancellation (and the module's own noise suppression and gain control,
//! when those are on), before encoding. For noise suppression of one's own, a level
//! meter, or a monitor.

use cxx::SharedPtr;
pub use webrtc_sys::capture_processing::CaptureProcessor;
use webrtc_sys::capture_processing::{ffi as sys_cp, CaptureProcessorWrapper};

/// The 10 ms frames captured since the process began, with or without a processor. It
/// stands still once the thread that captures has ended, whatever the device module says.
pub fn frames_captured() -> u64 {
    sys_cp::capture_frames_processed()
}

/// Whether nothing recorded is, just now, on its way through the processing to all that send
/// it. The thread that captures may stand still in between.
pub fn nothing_in_hand() -> bool {
    !sys_cp::recorded_in_hand()
}

/// The post-processor slot of an audio processing module. Holds at most one
/// [`CaptureProcessor`]; empty, captured audio passes as it is.
#[derive(Clone)]
pub struct CapturePostProcessor {
    sys_handle: SharedPtr<sys_cp::CaptureProcessorSlot>,
}

impl CapturePostProcessor {
    pub(crate) fn new(sys_handle: SharedPtr<sys_cp::CaptureProcessorSlot>) -> Self {
        Self { sys_handle }
    }

    /// Runs `processor` on every frame from now on, in place of any before it. The one
    /// replaced is dropped on this thread, never on the capture thread.
    pub fn set(&self, processor: Box<dyn CaptureProcessor>) {
        self.sys_handle.set(Box::new(CaptureProcessorWrapper::new(processor)));
    }

    /// Stops processing; the processor is dropped on this thread.
    pub fn clear(&self) {
        self.sys_handle.clear();
    }
}
