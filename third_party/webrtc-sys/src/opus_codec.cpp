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

#include "livekit/opus_codec.h"

#include <algorithm>
#include <string>

#include "livekit/rtc_error.h"

namespace livekit_ffi {

namespace {

constexpr opus_int32 kSampleRate = 48000;
// The most samples a packet can hold: 120 ms.
constexpr size_t kMaxPacketSamples = 5760;
// More than any packet needs; keeps sizes within libopus's 32 bits.
constexpr size_t kMaxPacketBytes = 61440;

[[noreturn]] void fail(const char* what, int code) {
  throw BridgeException(std::string("opus: ") + what + ": " +
                        opus_strerror(code));
}

void check(const char* what, int code) {
  if (code != OPUS_OK) {
    fail(what, code);
  }
}

// What libopus returned as a size: negative is an error, and it can't be more than the
// room it had.
size_t checked_size(const char* what, opus_int32 returned, size_t room) {
  if (returned < 0) {
    fail(what, returned);
  }
  if (static_cast<size_t>(returned) > room) {
    fail(what, OPUS_INTERNAL_ERROR);
  }
  return static_cast<size_t>(returned);
}

}  // namespace

OpusVoiceEncoder::OpusVoiceEncoder(int32_t bitrate) {
  // Some negative numbers mean "as many as possible" to libopus.
  if (bitrate <= 0) {
    fail("setting the bitrate", OPUS_BAD_ARG);
  }
  int error = OPUS_OK;
  encoder_.reset(
      opus_encoder_create(kSampleRate, 1, OPUS_APPLICATION_VOIP, &error));
  check("making an encoder", error);
  if (!encoder_) {
    fail("making an encoder", OPUS_ALLOC_FAIL);
  }
  check("setting the bitrate",
        opus_encoder_ctl(encoder_.get(), OPUS_SET_BITRATE(bitrate)));
}

size_t OpusVoiceEncoder::encode(rust::Slice<const int16_t> pcm,
                                rust::Slice<uint8_t> packet) {
  // libopus itself refuses a size that is no frame's.
  if (pcm.empty() || pcm.size() > kMaxPacketSamples) {
    fail("encoding", OPUS_BAD_ARG);
  }
  if (packet.empty()) {
    fail("encoding", OPUS_BUFFER_TOO_SMALL);
  }
  const size_t room = std::min(packet.size(), kMaxPacketBytes);
  const opus_int32 written =
      opus_encode(encoder_.get(), pcm.data(), static_cast<int>(pcm.size()),
                  packet.data(), static_cast<opus_int32>(room));
  return checked_size("encoding", written, room);
}

uint16_t OpusVoiceEncoder::lookahead() {
  opus_int32 samples = 0;
  check("reading the delay",
        opus_encoder_ctl(encoder_.get(), OPUS_GET_LOOKAHEAD(&samples)));
  return static_cast<uint16_t>(
      checked_size("reading the delay", samples, UINT16_MAX));
}

OpusVoiceDecoder::OpusVoiceDecoder() {
  int error = OPUS_OK;
  decoder_.reset(opus_decoder_create(kSampleRate, 1, &error));
  check("making a decoder", error);
  if (!decoder_) {
    fail("making a decoder", OPUS_ALLOC_FAIL);
  }
}

size_t OpusVoiceDecoder::decode(rust::Slice<const uint8_t> packet,
                                rust::Slice<int16_t> pcm) {
  // An empty packet would mean "make something up for a lost one" to libopus.
  if (packet.empty() || packet.size() > kMaxPacketBytes) {
    fail("decoding", OPUS_INVALID_PACKET);
  }
  const auto size = static_cast<opus_int32>(packet.size());
  const size_t samples = checked_size(
      "decoding", opus_packet_get_nb_samples(packet.data(), size, kSampleRate),
      kMaxPacketSamples);
  if (samples > pcm.size()) {
    fail("decoding", OPUS_BUFFER_TOO_SMALL);
  }
  const size_t room = std::min(pcm.size(), kMaxPacketSamples);
  const int decoded = opus_decode(decoder_.get(), packet.data(), size,
                                  pcm.data(), static_cast<int>(room), 0);
  return checked_size("decoding", decoded, room);
}

void OpusVoiceDecoder::reset() {
  check("resetting", opus_decoder_ctl(decoder_.get(), OPUS_RESET_STATE));
}

std::unique_ptr<OpusVoiceEncoder> create_opus_voice_encoder(int32_t bitrate) {
  return std::make_unique<OpusVoiceEncoder>(bitrate);
}

std::unique_ptr<OpusVoiceDecoder> create_opus_voice_decoder() {
  return std::make_unique<OpusVoiceDecoder>();
}

}  // namespace livekit_ffi
