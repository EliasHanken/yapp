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

//! YAPP: the Opus codec inside libwebrtc, for recordings outside a call: mono, 48 kHz,
//! 16-bit samples. `libwebrtc::native::opus` is what to use.

use crate::impl_thread_safety;

#[cxx::bridge(namespace = "livekit_ffi")]
pub mod ffi {
    // Sound to call from safe code: cxx checks these signatures against the C++ header,
    // slices carry their own length, which the C++ checks before giving libopus a pointer
    // and again on what it returns, failures are thrown as `BridgeException` and come out
    // as `Err`, and neither side keeps a pointer after a call. Nothing here calls back
    // into Rust, so no panic can reach C++.
    unsafe extern "C++" {
        include!("livekit/opus_codec.h");

        type OpusVoiceEncoder;

        fn create_opus_voice_encoder(bitrate: i32) -> Result<UniquePtr<OpusVoiceEncoder>>;
        fn encode(
            self: Pin<&mut OpusVoiceEncoder>,
            pcm: &[i16],
            packet: &mut [u8],
        ) -> Result<usize>;
        fn lookahead(self: Pin<&mut OpusVoiceEncoder>) -> Result<u16>;

        type OpusVoiceDecoder;

        fn create_opus_voice_decoder() -> Result<UniquePtr<OpusVoiceDecoder>>;
        fn decode(
            self: Pin<&mut OpusVoiceDecoder>,
            packet: &[u8],
            pcm: &mut [i16],
        ) -> Result<usize>;
        fn reset(self: Pin<&mut OpusVoiceDecoder>) -> Result<()>;
    }
}

// Sound: an encoder or decoder is one block of plain memory, with no tie to the thread it
// was made on and nothing shared between two of them. Not `Sync`: libopus doesn't lock,
// though every function above takes it `&mut` anyway.
impl_thread_safety!(ffi::OpusVoiceEncoder, Send);
impl_thread_safety!(ffi::OpusVoiceDecoder, Send);
