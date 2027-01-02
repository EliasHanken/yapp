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

// YAPP patch (third_party/README.md): an H.264 encoder of the application's own for
// shared screens, tried before libwebrtc's. Only on Windows.

#pragma once

#include <memory>

#include "api/environment/environment.h"
#include "api/video_codecs/sdp_video_format.h"
#include "api/video_codecs/video_encoder.h"
#include "rust/cxx.h"

namespace livekit_ffi {

// `software` for `format`, with the application's own encoder before it if the
// format is H.264 as that one writes it. Whenever that one can't be opened, for
// anything but a shared screen, and from the picture on at which it is lost,
// `software` does the work.
std::unique_ptr<webrtc::VideoEncoder> WithOwnH264(
    const webrtc::Environment& env,
    const webrtc::SdpVideoFormat& format,
    std::unique_ptr<webrtc::VideoEncoder> software);

// A line in the log: which encoder libwebrtc asks for.
void SayAskedFor(const webrtc::SdpVideoFormat& format);

}  // namespace livekit_ffi
