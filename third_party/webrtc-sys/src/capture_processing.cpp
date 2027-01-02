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

#include <atomic>

#include "modules/audio_processing/audio_buffer.h"

namespace livekit_ffi {
namespace {

// See capture_frames_processed.
std::atomic<uint64_t> frames_processed{0};

// See recorded_in_hand.
std::atomic<uint64_t> recorded_begun{0};
std::atomic<uint64_t> recorded_handed_on{0};

}  // namespace

uint64_t capture_frames_processed() {
  return frames_processed.load(std::memory_order_relaxed);
}

bool recorded_in_hand() {
  // In this order: equal, there was none at the first look.
  uint64_t handed_on = recorded_handed_on.load();
  return handed_on != recorded_begun.load();
}

RecordedInHand::RecordedInHand() {
  recorded_begun.fetch_add(1);
}

RecordedInHand::~RecordedInHand() {
  recorded_handed_on.fetch_add(1);
}

void CaptureProcessorSlot::set(
    rust::Box<CaptureProcessorWrapper> processor) const {
  std::optional<rust::Box<CaptureProcessorWrapper>> replaced(
      std::move(processor));
  // The new processor is set up for the current format outside the lock, so
  // the capture thread never waits on that; it goes in under the lock only if
  // the format didn't change meanwhile, else it is set up again.
  int set_up_for = -1;
  while (true) {
    int rate, channels, version;
    {
      std::lock_guard<std::mutex> lock(mutex_);
      if (format_version_ == set_up_for) {
        processor_.swap(replaced);
        break;
      }
      rate = sample_rate_hz_;
      channels = num_channels_;
      version = format_version_;
    }
    if (rate > 0) {
      (*replaced)->initialize(rate, channels);
    }
    set_up_for = version;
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
  // On the capture thread (or while the APM is set up): the processor in the
  // slot is set up here, under the lock, which only blocks setting another.
  std::lock_guard<std::mutex> lock(mutex_);
  sample_rate_hz_ = sample_rate_hz;
  num_channels_ = num_channels;
  ++format_version_;
  if (processor_) {
    (*processor_)->initialize(sample_rate_hz, num_channels);
  }
}

void CaptureProcessorSlot::process(webrtc::AudioBuffer* audio) const {
  frames_processed.fetch_add(1, std::memory_order_relaxed);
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

void cancel_echo_of_two_sides(webrtc::BuiltinAudioProcessingBuilder& builder) {
  webrtc::EchoCanceller3Config one;
  auto two = webrtc::EchoCanceller3Config::CreateDefaultMultichannelConfig();
  one.multi_channel.detect_stereo_content = false;
  two.multi_channel.detect_stereo_content = false;
  builder.SetEchoCancellerConfig(one, two);
}

}  // namespace livekit_ffi
