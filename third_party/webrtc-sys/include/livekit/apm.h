/*
 * Copyright 2025 LiveKit, Inc.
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

#include <memory>

#include "api/scoped_refptr.h"
#include "api/video_codecs/video_decoder_factory.h"
#include "api/video_codecs/video_encoder_factory.h"
#include "modules/audio_processing/aec3/echo_canceller3.h"
#include "modules/audio_processing/audio_buffer.h"
#include "livekit/capture_processing.h"

namespace livekit_ffi {

struct AudioProcessingConfig {
  bool echo_canceller_enabled;
  bool gain_controller_enabled;
  bool high_pass_filter_enabled;
  bool noise_suppression_enabled;
  // YAPP patch: where the gain control starts, and the most it gives; libwebrtc's
  // own values unless set (`create_gain_control`).
  float initial_gain_db =
      webrtc::AudioProcessing::Config::GainController2::AdaptiveDigital()
          .initial_gain_db;
  float max_gain_db =
      webrtc::AudioProcessing::Config::GainController2::AdaptiveDigital()
          .max_gain_db;

  webrtc::AudioProcessing::Config ToWebrtcConfig() const {
    webrtc::AudioProcessing::Config config;
    config.echo_canceller.enabled = echo_canceller_enabled;
    config.gain_controller2.enabled = gain_controller_enabled;
    config.gain_controller2.adaptive_digital.enabled = gain_controller_enabled;
    config.gain_controller2.adaptive_digital.initial_gain_db = initial_gain_db;
    config.gain_controller2.adaptive_digital.max_gain_db = max_gain_db;
    config.high_pass_filter.enabled = high_pass_filter_enabled;
    config.noise_suppression.enabled = noise_suppression_enabled;
    return config;
  }
};

class AudioProcessingModule {
 public:
  AudioProcessingModule(const AudioProcessingConfig& config);

  int process_stream(const int16_t* src,
                     size_t src_len,
                     int16_t* dst,
                     size_t dst_len,
                     int sample_rate,
                     int num_channels);

  int process_reverse_stream(const int16_t* src,
                             size_t src_len,
                             int16_t* dst,
                             size_t dst_len,
                             int sample_rate,
                             int num_channels);

  int set_stream_delay_ms(int delay_ms);

  // Runs after this module's own processing, as in a factory's.
  std::shared_ptr<CaptureProcessorSlot> capture_processor() const {
    return capture_processor_;
  }

 private:
  std::shared_ptr<CaptureProcessorSlot> capture_processor_ =
      std::make_shared<CaptureProcessorSlot>();
  webrtc::scoped_refptr<webrtc::AudioProcessing> apm_;
};

std::unique_ptr<AudioProcessingModule> create_apm(
    bool echo_canceller_enabled,
    bool gain_controller_enabled,
    bool high_pass_filter_enabled,
    bool noise_suppression_enabled);

// YAPP patch: gain control alone, starting at `initial_gain_db` and giving at most
// `max_gain_db`.
std::unique_ptr<AudioProcessingModule> create_gain_control(
    float initial_gain_db,
    float max_gain_db);

}  // namespace livekit_ffi
