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

//! YAPP: the Opus codec that libwebrtc brings, for recordings outside a call. Mono,
//! 48 kHz, 16-bit samples.

use cxx::UniquePtr;
use thiserror::Error;
use webrtc_sys::opus_codec as sys;

/// The most samples one packet decodes to: 120 ms.
pub const MAX_PACKET_SAMPLES: usize = 5_760;

/// What libopus refused, in its words.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct OpusError(String);

impl From<cxx::Exception> for OpusError {
    fn from(e: cxx::Exception) -> Self {
        OpusError(e.what().to_owned())
    }
}

/// Encodes one recording. Its memory is freed when it's dropped.
pub struct OpusEncoder(UniquePtr<sys::ffi::OpusVoiceEncoder>);

impl OpusEncoder {
    /// Tuned for speech, at `bitrate` bits a second on average.
    pub fn new(bitrate: u32) -> Result<OpusEncoder, OpusError> {
        // libopus brings a high one down to what it can do.
        let bitrate = i32::try_from(bitrate).unwrap_or(i32::MAX);
        Ok(OpusEncoder(sys::ffi::create_opus_voice_encoder(bitrate)?))
    }

    /// Encode one frame of 2.5, 5, 10, 20, 40, 60, 80, 100 or 120 ms into `packet`;
    /// returns the packet's size. No packet is larger than `packet`: one too small for
    /// the bitrate costs quality.
    pub fn encode(&mut self, pcm: &[i16], packet: &mut [u8]) -> Result<usize, OpusError> {
        Ok(self.0.pin_mut().encode(pcm, packet)?)
    }

    /// How many samples behind it is: what a player drops at the start.
    pub fn lookahead(&mut self) -> Result<u16, OpusError> {
        Ok(self.0.pin_mut().lookahead()?)
    }
}

/// Decodes one recording. Its memory is freed when it's dropped.
pub struct OpusDecoder(UniquePtr<sys::ffi::OpusVoiceDecoder>);

impl OpusDecoder {
    pub fn new() -> Result<OpusDecoder, OpusError> {
        Ok(OpusDecoder(sys::ffi::create_opus_voice_decoder()?))
    }

    /// Decode one packet, which may be anyone's bytes, into `pcm`; returns how many
    /// samples it had. Room for [`MAX_PACKET_SAMPLES`] is always enough.
    pub fn decode(&mut self, packet: &[u8], pcm: &mut [i16]) -> Result<usize, OpusError> {
        Ok(self.0.pin_mut().decode(packet, pcm)?)
    }

    /// Forget what came before, to go on from another place in the recording.
    pub fn reset(&mut self) -> Result<(), OpusError> {
        Ok(self.0.pin_mut().reset()?)
    }
}
