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

#include "livekit/capture_processing.h"

#include "modules/audio_processing/audio_buffer.h"

namespace livekit_ffi {

void CaptureProcessorSlot::set(
    rust::Box<CaptureProcessorWrapper> processor) const {
  std::optional<rust::Box<CaptureProcessorWrapper>> replaced(
      std::move(processor));
  {
    std::lock_guard<std::mutex> lock(mutex_);
    if (sample_rate_hz_ > 0) {
      (*replaced)->initialize(sample_rate_hz_, num_channels_);
    }
    processor_.swap(replaced);
  }
  // The one replaced is dropped here: outside the lock, so the capture thread
  // never waits on it.
}

void CaptureProcessorSlot::clear() const {
  std::optional<rust::Box<CaptureProcessorWrapper>> removed;
  {
    std::lock_guard<std::mutex> lock(mutex_);
    processor_.swap(removed);
  }
}

void CaptureProcessorSlot::initialize(int sample_rate_hz,
                                      int num_channels) const {
  std::lock_guard<std::mutex> lock(mutex_);
  sample_rate_hz_ = sample_rate_hz;
  num_channels_ = num_channels;
  if (processor_) {
    (*processor_)->initialize(sample_rate_hz, num_channels);
  }
}

void CaptureProcessorSlot::process(webrtc::AudioBuffer* audio) const {
  std::lock_guard<std::mutex> lock(mutex_);
  if (!processor_) {
    return;
  }
  // Full band, one buffer per channel, samples scaled as 16-bit PCM.
  for (size_t channel = 0; channel < audio->num_channels(); ++channel) {
    rust::Slice<float> samples(audio->channels()[channel], audio->num_frames());
    (*processor_)->process(channel, samples);
  }
}

void CaptureProcessorForwarder::Initialize(int sample_rate_hz,
                                           int num_channels) {
  slot_->initialize(sample_rate_hz, num_channels);
}

void CaptureProcessorForwarder::Process(webrtc::AudioBuffer* audio) {
  slot_->process(audio);
}

std::string CaptureProcessorForwarder::ToString() const {
  return "livekit_capture_processor";
}

void CaptureProcessorForwarder::SetRuntimeSetting(
    webrtc::AudioProcessing::RuntimeSetting setting) {}

}  // namespace livekit_ffi
