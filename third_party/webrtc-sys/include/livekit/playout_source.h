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

// YAPP patch (third_party/README.md): a sound of the application's own in the
// call's playout.

#pragma once

#include <cstddef>
#include <cstdint>
#include <memory>
#include <vector>

#include "api/audio/audio_frame.h"
#include "api/scoped_refptr.h"
#include "livekit/playout_processing.h"
#include "rust/cxx.h"

namespace livekit_ffi {
class PlayoutSourceSlot;
class PlayoutSourceWrapper;
class PlayoutMix;
}  // namespace livekit_ffi
#include "webrtc-sys/src/playout_source.rs.h"

namespace livekit_ffi {

// Where the application's own sound sits in the mix that is played: with
// everyone's tracks, so on the same device, and in the echo canceller's
// reference, which is taken from the mix. Nothing of it reaches what the
// microphone captured. Empty, the mix is what it is without a slot.
class PlayoutSourceSlot {
 public:
  explicit PlayoutSourceSlot(webrtc::scoped_refptr<PlayoutMixer> mixer);

  // Plays `source` from the next frame, in place of the one before it. False,
  // and nothing plays, if no track is being received: libwebrtc only plays
  // while one is.
  bool set(rust::Box<PlayoutSourceWrapper> source) const;
  // Ends it. Once this returns the source is never asked again. Waits for a
  // frame in progress, so never call it from a source.
  void clear() const;

 private:
  const webrtc::scoped_refptr<PlayoutMixer> mixer_;
};

std::shared_ptr<PlayoutSourceSlot> new_playout_source_slot(
    webrtc::scoped_refptr<PlayoutMixer> mixer);

// A factory's mixer by itself, so that what a slot puts in the mix can be
// looked at without a connection or a device.
class PlayoutMix {
 public:
  PlayoutMix();
  ~PlayoutMix();

  std::shared_ptr<PlayoutSourceSlot> playout_source() const;
  // Whether someone is received, here someone silent. No one is at first.
  void set_received(bool received) const;
  // Someone more is received, who says what `source` gives, through `processor`
  // as a track's would go. Until the mix goes.
  void add_voice(rust::Box<PlayoutSourceWrapper> source,
                 std::shared_ptr<PlayoutProcessorSink> processor) const;
  // The next 10 ms, channels interleaved.
  rust::Vec<int16_t> mix(size_t num_channels) const;

 private:
  class Silent;
  class Spoken;

  const webrtc::scoped_refptr<PlayoutMixer> mixer_;
  const std::shared_ptr<PlayoutSourceSlot> slot_;
  const std::unique_ptr<Silent> silent_;
  mutable std::vector<std::unique_ptr<webrtc::AudioMixer::Source>> voices_;
  mutable bool received_ = false;
  mutable webrtc::AudioFrame frame_;
};

std::unique_ptr<PlayoutMix> create_playout_mix();

}  // namespace livekit_ffi
