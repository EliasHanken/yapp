/*
 * Copyright 2026 LiveKit, Inc.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

#pragma once

#include <cstddef>
#include <cstdint>
#include <memory>

#include "rust/cxx.h"
#include "third_party/opus/src/include/opus.h"

namespace livekit_ffi {

// YAPP: libopus as it is inside libwebrtc.a, for recordings outside a call: mono,
// 48 kHz. Every size is checked before libopus sees a pointer and once more on what it
// returns; every failure is thrown. Each class owns its libopus state through a
// unique_ptr, so it is freed also when a constructor throws.

class OpusVoiceEncoder {
 public:
  explicit OpusVoiceEncoder(int32_t bitrate);

  // One frame (2.5 to 120 ms) into one packet; returns the packet's size.
  size_t encode(rust::Slice<const int16_t> pcm, rust::Slice<uint8_t> packet);

  // The samples a decoder must drop at the start.
  uint16_t lookahead();

 private:
  struct Destroy {
    void operator()(OpusEncoder* encoder) const {
      opus_encoder_destroy(encoder);
    }
  };
  std::unique_ptr<OpusEncoder, Destroy> encoder_;
};

class OpusVoiceDecoder {
 public:
  OpusVoiceDecoder();

  // One packet; returns how many samples it had. Refused if `pcm` can't hold them.
  size_t decode(rust::Slice<const uint8_t> packet, rust::Slice<int16_t> pcm);

  // Forget what was decoded, to go on from another place.
  void reset();

 private:
  struct Destroy {
    void operator()(OpusDecoder* decoder) const {
      opus_decoder_destroy(decoder);
    }
  };
  std::unique_ptr<OpusDecoder, Destroy> decoder_;
};

std::unique_ptr<OpusVoiceEncoder> create_opus_voice_encoder(int32_t bitrate);
std::unique_ptr<OpusVoiceDecoder> create_opus_voice_decoder();

}  // namespace livekit_ffi
