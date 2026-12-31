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

//! Application processing of one remote track's audio as it is played: after the jitter
//! buffer and decoding, before the mixer. The echo canceller's reference is the mix, so
//! it hears what the processor made. For a volume or levelling per person. Set with
//! [`RtcAudioTrack::set_playout_processor`](crate::audio_track::RtcAudioTrack::set_playout_processor).

pub use webrtc_sys::playout_processing::{frames_mixed, OnlyProcessed, PlayoutProcessor};
