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

#include <memory>
#include <mutex>
#include <optional>
#include <string>

#include "api/audio/audio_processing.h"
#include "api/audio/builtin_audio_processing_builder.h"
#include "rust/cxx.h"

namespace livekit_ffi {
class CaptureProcessorSlot;
class CaptureProcessorWrapper;
}  // namespace livekit_ffi
#include "webrtc-sys/src/capture_processing.rs.h"

namespace livekit_ffi {

// Where an application's capture post-processor sits. The audio processing
// module (APM) runs it on every captured 10 ms frame, after its own echo
// cancellation, noise suppression and gain control, before encoding. Empty, it
// leaves the audio as it is. A processor can be set, swapped and cleared at any
// time: it is set up for the current format before it goes in, and the capture
// thread only ever waits for the swap itself. The swap waits for a frame in
// progress to finish.
class CaptureProcessorSlot {
 public:
  void set(rust::Box<CaptureProcessorWrapper> processor) const;
  void clear() const;

  // Called by the APM, on its capture thread.
  void initialize(int sample_rate_hz, int num_channels) const;
  void process(webrtc::AudioBuffer* audio) const;

 private:
  mutable std::mutex mutex_;
  mutable std::optional<rust::Box<CaptureProcessorWrapper>> processor_;
  mutable int sample_rate_hz_ = 0;
  mutable int num_channels_ = 0;
  // Counts format changes, so a processor set up outside the lock is known to
  // be set up for the format in force when it goes in.
  mutable int format_version_ = 0;
};

// The 10 ms frames captured so far in this process, with or without a processor in
// the slot. It stands still once the thread that captures has ended.
uint64_t capture_frames_processed();

// YAPP patch: whether something recorded is, just now, on its way through the APM to
// all that send it. It counts while one of these is there (AdmProxy).
bool recorded_in_hand();

class RecordedInHand {
 public:
  RecordedInHand();
  ~RecordedInHand();
  RecordedInHand(const RecordedInHand&) = delete;
  RecordedInHand& operator=(const RecordedInHand&) = delete;
};

// The webrtc::CustomProcessing an APM owns; it hands every call on to a slot
// that outlives the APM's own copy.
class CaptureProcessorForwarder : public webrtc::CustomProcessing {
 public:
  explicit CaptureProcessorForwarder(std::shared_ptr<CaptureProcessorSlot> slot)
      : slot_(std::move(slot)) {}

  void Initialize(int sample_rate_hz, int num_channels) override;
  void Process(webrtc::AudioBuffer* audio) override;
  std::string ToString() const override;
  void SetRuntimeSetting(
      webrtc::AudioProcessing::RuntimeSetting setting) override;

 private:
  std::shared_ptr<CaptureProcessorSlot> slot_;
};

// YAPP patch: gives `builder` an echo canceller that takes the two sides of
// what's played as two from the start. Left alone, it takes them for one until
// they've differed for a while. Then it begins anew, and the echo comes through
// until it has learned the room again.
void cancel_echo_of_two_sides(webrtc::BuiltinAudioProcessingBuilder& builder);

}  // namespace livekit_ffi
