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
#include <map>
#include <memory>

#include "api/audio/audio_frame.h"
#include "api/audio/audio_mixer.h"
#include "api/scoped_refptr.h"
#include "livekit/audio_track.h"
#include "rtc_base/synchronization/mutex.h"
#include "rtc_base/thread_annotations.h"
#include "rust/cxx.h"

namespace livekit_ffi {
class PlayoutProcessorWrapper;

struct PlayoutProcessorSink {
  const std::shared_ptr<webrtc::AudioTrackSinkInterface> sink;
};
}  // namespace livekit_ffi
#include "webrtc-sys/src/playout_processing.rs.h"

namespace livekit_ffi {

// Runs `processor` on every 10 ms frame of a remote track about to be played:
// after the jitter buffer and decoding, before the mixer, so the echo
// canceller's reference (taken from the mix) is what is really played. Replaces
// the one before it. A track's sinks still get the audio as it was received.
void set_playout_processor(const AudioTrack& track,
                           rust::Box<PlayoutProcessorWrapper> processor);
// What puts `processor` on a track, as above.
std::shared_ptr<PlayoutProcessorSink> new_playout_processor_sink(
    rust::Box<PlayoutProcessorWrapper> processor);
// Stops processing the track's audio.
void clear_playout_processor(const AudioTrack& track);

// While held at least once, a source whose track has no processor is silent.
// That takes in the sources that feed no track at all: libwebrtc makes one for
// each SSRC that arrives without having been announced, and plays it.
void hold_unclaimed_playout();
void release_unclaimed_playout();
// The frames silenced so far.
uint64_t unclaimed_playout_silenced();

// The 10 ms frames mixed so far in this process, silent ones too. The thread that
// plays asks for each, so it stands still once that thread has ended.
uint64_t playout_frames_mixed();

// The factory's mixer: libwebrtc's own, with each source's frame handed to its
// track's playout processor (if it has one) on the way in.
//
// The mixer knows a source by its SSRC and an application knows it as a track,
// and nothing public maps one to the other. But libwebrtc calls a track's sinks
// from inside the source's GetAudioFrameWithInfo. So a track with a processor
// has a sink that notes the processor for the thread it is called on, and the
// source's wrapper, back from that same call, takes the note and runs it. It
// can't go stale: there is a note only for the frame that was just made.
class PlayoutMixer : public webrtc::AudioMixer {
 public:
  PlayoutMixer();
  ~PlayoutMixer() override;

  bool AddSource(Source* audio_source) override;
  void RemoveSource(Source* audio_source) override;
  void Mix(size_t number_of_channels,
           webrtc::AudioFrame* audio_frame_for_mixing) override;

  // One source of the application's own beside the tracks (playout_source.h), in
  // place of the one before it. False, and it isn't added, while there are no
  // tracks: nobody mixes then. The last track to go takes it along.
  bool SetOwnSource(std::unique_ptr<Source> source);
  // Removes it. Waits for a mix in progress.
  void ClearOwnSource();

 private:
  class ProcessedSource;

  std::unique_ptr<Source> TakeOwnSource() RTC_EXCLUSIVE_LOCKS_REQUIRED(mutex_);

  const webrtc::scoped_refptr<webrtc::AudioMixer> mixer_;
  // Never held while mixing: only adding and removing sources take it.
  webrtc::Mutex mutex_;
  std::map<Source*, std::unique_ptr<ProcessedSource>> sources_
      RTC_GUARDED_BY(mutex_);
  std::unique_ptr<Source> own_source_ RTC_GUARDED_BY(mutex_);
};

}  // namespace livekit_ffi
