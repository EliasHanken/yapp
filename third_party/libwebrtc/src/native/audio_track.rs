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

use cxx::SharedPtr;
use sys_at::ffi::audio_to_media;
use webrtc_sys::audio_track as sys_at;
use webrtc_sys::playout_processing::{ffi as sys_pp, PlayoutProcessor, PlayoutProcessorWrapper};

use super::media_stream_track::impl_media_stream_track;
use crate::audio_source::AudioSourceOptions;
use crate::media_stream_track::RtcTrackState;
use crate::{RtcError, RtcErrorType};

#[derive(Clone)]
pub struct RtcAudioTrack {
    pub(crate) sys_handle: SharedPtr<sys_at::ffi::AudioTrack>,
}

impl RtcAudioTrack {
    impl_media_stream_track!(audio_to_media);

    pub fn sys_handle(&self) -> SharedPtr<sys_at::ffi::MediaStreamTrack> {
        audio_to_media(self.sys_handle.clone())
    }

    pub fn set_audio_processing_options(&self, options: AudioSourceOptions) -> Result<(), RtcError> {
        let refused = self.sys_handle.set_audio_processing_options(&options.into());
        if refused.is_empty() {
            Ok(())
        } else {
            Err(RtcError { error_type: RtcErrorType::InvalidState, message: refused })
        }
    }

    pub fn set_playout_processor(&self, processor: Box<dyn PlayoutProcessor>) {
        let processor = Box::new(PlayoutProcessorWrapper::new(processor));
        sys_pp::set_playout_processor(&self.sys_handle, processor);
    }

    pub fn clear_playout_processor(&self) {
        sys_pp::clear_playout_processor(&self.sys_handle);
    }
}
