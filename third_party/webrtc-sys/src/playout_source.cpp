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

#include "livekit/playout_source.h"

#include <utility>

#include "api/make_ref_counted.h"

namespace livekit_ffi {
namespace {

// What a source gives: mono at the highest rate the mixer mixes at, so while
// one plays the mix is at this rate and nothing needs resampling.
constexpr int kSampleRate = 48000;
constexpr size_t kSamplesPerFrame = kSampleRate / 100;

// Makes `frame` 10 ms of silence.
void Silence(webrtc::AudioFrame* frame, int sample_rate_hz) {
  frame->UpdateFrame(/*timestamp=*/0, /*data=*/nullptr, sample_rate_hz / 100,
                     sample_rate_hz, webrtc::AudioFrame::kNormalSpeech,
                     webrtc::AudioFrame::kVadUnknown, /*num_channels=*/1);
}

class OwnSource : public webrtc::AudioMixer::Source {
 public:
  explicit OwnSource(rust::Box<PlayoutSourceWrapper> source)
      : source_(std::move(source)) {}

  AudioFrameInfo GetAudioFrameWithInfo(int sample_rate_hz,
                                       webrtc::AudioFrame* frame) override {
    Silence(frame, sample_rate_hz);
    // The mixer asks for the highest rate its sources prefer, this one's.
    if (sample_rate_hz != kSampleRate) {
      return AudioFrameInfo::kMuted;
    }
    const bool sounds = source_->fill(
        rust::Slice<int16_t>(frame->mutable_data(), kSamplesPerFrame));
    if (!sounds) {
      frame->Mute();
      return AudioFrameInfo::kMuted;
    }
    return AudioFrameInfo::kNormal;
  }

  // It is no RTP stream.
  int Ssrc() const override { return 0; }
  int PreferredSampleRate() const override { return kSampleRate; }

 private:
  // Only the thread that mixes uses it.
  rust::Box<PlayoutSourceWrapper> source_;
};

}  // namespace

PlayoutSourceSlot::PlayoutSourceSlot(webrtc::scoped_refptr<PlayoutMixer> mixer)
    : mixer_(std::move(mixer)) {}

bool PlayoutSourceSlot::set(rust::Box<PlayoutSourceWrapper> source) const {
  return mixer_->SetOwnSource(std::make_unique<OwnSource>(std::move(source)));
}

void PlayoutSourceSlot::clear() const {
  mixer_->ClearOwnSource();
}

std::shared_ptr<PlayoutSourceSlot> new_playout_source_slot(
    webrtc::scoped_refptr<PlayoutMixer> mixer) {
  return std::make_shared<PlayoutSourceSlot>(std::move(mixer));
}

class PlayoutMix::Silent : public webrtc::AudioMixer::Source {
 public:
  AudioFrameInfo GetAudioFrameWithInfo(int sample_rate_hz,
                                       webrtc::AudioFrame* frame) override {
    Silence(frame, sample_rate_hz);
    return AudioFrameInfo::kMuted;
  }
  int Ssrc() const override { return 1; }
  int PreferredSampleRate() const override { return 16000; }
};

// A voice as a receiver gives it: a track's sinks are called from inside.
class PlayoutMix::Spoken : public OwnSource {
 public:
  Spoken(rust::Box<PlayoutSourceWrapper> source,
         std::shared_ptr<PlayoutProcessorSink> processor,
         int ssrc)
      : OwnSource(std::move(source)),
        processor_(std::move(processor)),
        ssrc_(ssrc) {}

  AudioFrameInfo GetAudioFrameWithInfo(int sample_rate_hz,
                                       webrtc::AudioFrame* frame) override {
    const AudioFrameInfo info =
        OwnSource::GetAudioFrameWithInfo(sample_rate_hz, frame);
    processor_->sink->OnData(frame->data(), 16, sample_rate_hz,
                             frame->num_channels(),
                             frame->samples_per_channel());
    return info;
  }
  int Ssrc() const override { return ssrc_; }

 private:
  const std::shared_ptr<PlayoutProcessorSink> processor_;
  const int ssrc_;
};

PlayoutMix::PlayoutMix()
    : mixer_(webrtc::make_ref_counted<PlayoutMixer>()),
      slot_(new_playout_source_slot(mixer_)),
      silent_(std::make_unique<Silent>()) {}

PlayoutMix::~PlayoutMix() {
  slot_->clear();
  set_received(false);
  for (const auto& voice : voices_) {
    mixer_->RemoveSource(voice.get());
  }
}

std::shared_ptr<PlayoutSourceSlot> PlayoutMix::playout_source() const {
  return slot_;
}

void PlayoutMix::set_received(bool received) const {
  if (received == received_) {
    return;
  }
  received_ = received;
  if (received) {
    mixer_->AddSource(silent_.get());
  } else {
    mixer_->RemoveSource(silent_.get());
  }
}

void PlayoutMix::add_voice(
    rust::Box<PlayoutSourceWrapper> source,
    std::shared_ptr<PlayoutProcessorSink> processor) const {
  // 0 and 1 are taken, above.
  const int ssrc = static_cast<int>(voices_.size()) + 2;
  voices_.push_back(std::make_unique<Spoken>(std::move(source),
                                             std::move(processor), ssrc));
  mixer_->AddSource(voices_.back().get());
}

rust::Vec<int16_t> PlayoutMix::mix(size_t num_channels) const {
  mixer_->Mix(num_channels, &frame_);
  rust::Vec<int16_t> mixed;
  const size_t samples = frame_.samples_per_channel() * frame_.num_channels();
  mixed.reserve(samples);
  // Zeros if the frame is muted.
  const int16_t* data = frame_.data();
  for (size_t i = 0; i < samples; ++i) {
    mixed.push_back(data[i]);
  }
  return mixed;
}

std::unique_ptr<PlayoutMix> create_playout_mix() {
  return std::make_unique<PlayoutMix>();
}

}  // namespace livekit_ffi
