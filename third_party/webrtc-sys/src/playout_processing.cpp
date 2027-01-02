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

#include "livekit/playout_processing.h"

#include <atomic>
#include <utility>

#include "api/make_ref_counted.h"
#include "modules/audio_mixer/audio_mixer_impl.h"

namespace livekit_ffi {
namespace {

// A track's processor. Only the thread that mixes runs it.
class TrackProcessor {
 public:
  explicit TrackProcessor(rust::Box<PlayoutProcessorWrapper> processor)
      : processor_(std::move(processor)) {}

  // `in_stereo`: two channels are played.
  void process(webrtc::AudioFrame* frame, bool in_stereo) {
    const size_t samples = frame->samples_per_channel() * frame->num_channels();
    processor_->process(frame->sample_rate_hz(), frame->num_channels(),
                        rust::Slice<int16_t>(frame->mutable_data(), samples));
    // The frame has room for more than it holds.
    if (in_stereo && frame->num_channels() == 1 &&
        2 * samples <= frame->max_16bit_samples() &&
        processor_->spread(
            frame->sample_rate_hz(),
            rust::Slice<int16_t>(frame->mutable_data(), 2 * samples))) {
      frame->SetLayoutAndNumChannels(webrtc::CHANNEL_LAYOUT_STEREO, 2);
    }
  }

 private:
  rust::Box<PlayoutProcessorWrapper> processor_;
};

// The processor for the frame being made on this thread. Shared, as the track
// may drop its processor between the sink's call and the frame's processing.
thread_local std::shared_ptr<TrackProcessor> noted;

// How many channels the mix being made on this thread has.
thread_local size_t mixed_channels = 0;

// See hold_unclaimed_playout.
std::atomic<int> unclaimed_holds{0};
std::atomic<uint64_t> unclaimed_silenced{0};

// See playout_frames_mixed.
std::atomic<uint64_t> frames_mixed{0};

// The sink that notes its track's processor.
class ProcessorNote : public webrtc::AudioTrackSinkInterface {
 public:
  explicit ProcessorNote(std::shared_ptr<TrackProcessor> processor)
      : processor_(std::move(processor)) {}

  void OnData(const void* audio_data,
              int bits_per_sample,
              int sample_rate,
              size_t number_of_channels,
              size_t number_of_frames) override {
    noted = processor_;
  }

 private:
  const std::shared_ptr<TrackProcessor> processor_;
};

}  // namespace

std::shared_ptr<PlayoutProcessorSink> new_playout_processor_sink(
    rust::Box<PlayoutProcessorWrapper> processor) {
  return std::make_shared<PlayoutProcessorSink>(
      PlayoutProcessorSink{std::make_shared<ProcessorNote>(
          std::make_shared<TrackProcessor>(std::move(processor)))});
}

void set_playout_processor(const AudioTrack& track,
                           rust::Box<PlayoutProcessorWrapper> processor) {
  track.set_playout_sink(
      new_playout_processor_sink(std::move(processor))->sink);
}

void clear_playout_processor(const AudioTrack& track) {
  track.set_playout_sink(nullptr);
}

void hold_unclaimed_playout() {
  unclaimed_holds.fetch_add(1);
}

void release_unclaimed_playout() {
  unclaimed_holds.fetch_sub(1);
}

uint64_t unclaimed_playout_silenced() {
  return unclaimed_silenced.load();
}

uint64_t playout_frames_mixed() {
  return frames_mixed.load(std::memory_order_relaxed);
}

class PlayoutMixer::ProcessedSource : public webrtc::AudioMixer::Source {
 public:
  explicit ProcessedSource(Source* source) : source_(source) {}

  AudioFrameInfo GetAudioFrameWithInfo(int sample_rate_hz,
                                       webrtc::AudioFrame* frame) override {
    noted = nullptr;
    AudioFrameInfo info = source_->GetAudioFrameWithInfo(sample_rate_hz, frame);
    std::shared_ptr<TrackProcessor> processor = std::move(noted);
    // A muted frame has no samples to change.
    if (processor && info == AudioFrameInfo::kNormal && !frame->muted()) {
      processor->process(frame, mixed_channels == 2);
    } else if (!processor && info == AudioFrameInfo::kNormal &&
               !frame->muted() && unclaimed_holds.load() > 0) {
      frame->Mute();
      info = AudioFrameInfo::kMuted;
      unclaimed_silenced.fetch_add(1);
    }
    return info;
  }

  int Ssrc() const override { return source_->Ssrc(); }
  int PreferredSampleRate() const override {
    return source_->PreferredSampleRate();
  }

 private:
  Source* const source_;
};

// What libwebrtc makes for itself when it's given no mixer.
PlayoutMixer::PlayoutMixer() : mixer_(webrtc::AudioMixerImpl::Create()) {}

PlayoutMixer::~PlayoutMixer() = default;

bool PlayoutMixer::AddSource(Source* audio_source) {
  webrtc::MutexLock lock(&mutex_);
  auto processed = std::make_unique<ProcessedSource>(audio_source);
  if (!mixer_->AddSource(processed.get())) {
    return false;
  }
  sources_[audio_source] = std::move(processed);
  return true;
}

void PlayoutMixer::RemoveSource(Source* audio_source) {
  // Here and below: dropped once the lock is let go of, as what it holds may call
  // back in as it goes.
  std::unique_ptr<Source> cut_off;
  webrtc::MutexLock lock(&mutex_);
  auto it = sources_.find(audio_source);
  if (it == sources_.end()) {
    return;
  }
  // Waits for a mix in progress, so nobody uses the wrapper once it's erased.
  mixer_->RemoveSource(it->second.get());
  sources_.erase(it);
  if (sources_.empty()) {
    // Nobody mixes from here on. What's left of it would come out when someone
    // next comes.
    cut_off = TakeOwnSource();
  }
}

bool PlayoutMixer::SetOwnSource(std::unique_ptr<Source> source) {
  std::unique_ptr<Source> before;
  webrtc::MutexLock lock(&mutex_);
  if (sources_.empty()) {
    return false;
  }
  before = TakeOwnSource();
  if (!mixer_->AddSource(source.get())) {
    return false;
  }
  own_source_ = std::move(source);
  return true;
}

void PlayoutMixer::ClearOwnSource() {
  std::unique_ptr<Source> before;
  webrtc::MutexLock lock(&mutex_);
  before = TakeOwnSource();
}

std::unique_ptr<PlayoutMixer::Source> PlayoutMixer::TakeOwnSource() {
  if (own_source_) {
    // Waits for a mix in progress, as above.
    mixer_->RemoveSource(own_source_.get());
  }
  return std::move(own_source_);
}

void PlayoutMixer::Mix(size_t number_of_channels,
                       webrtc::AudioFrame* audio_frame_for_mixing) {
  mixed_channels = number_of_channels;
  mixer_->Mix(number_of_channels, audio_frame_for_mixing);
  frames_mixed.fetch_add(1, std::memory_order_relaxed);
}

}  // namespace livekit_ffi
