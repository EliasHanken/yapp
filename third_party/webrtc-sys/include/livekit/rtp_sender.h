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

#include <condition_variable>
#include <memory>
#include <mutex>

#include "api/frame_transformer_interface.h"
#include "api/peer_connection_interface.h"
#include "api/rtp_sender_interface.h"
#include "api/scoped_refptr.h"
#include "livekit/media_stream.h"
#include "livekit/rtc_error.h"
#include "livekit/rtp_parameters.h"
#include "rust/cxx.h"

namespace livekit_ffi {
class EncoderHoldHandle;
class RtpSender;
}
#include "webrtc-sys/src/rtp_sender.rs.h"

namespace livekit_ffi {

// YAPP patch, for tests: a busy computer on demand. libwebrtc encodes a sender's sound on
// a queue of that sender's own, and registers a transformer on it too: this one waits there
// until it's released, and all that's handed in to be encoded waits behind it. Nothing else
// is held up, as nothing of the encoder's is locked meanwhile. Changes no packet.
class EncoderHold : public webrtc::FrameTransformerInterface {
 public:
  void Transform(
      std::unique_ptr<webrtc::TransformableFrameInterface> frame) override;
  void RegisterTransformedFrameCallback(
      webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback) override;
  void UnregisterTransformedFrameCallback() override;

  bool has_caught() const;
  void release();

 private:
  mutable std::mutex mutex_;
  std::condition_variable released_;
  bool held_ = true;
  bool caught_ = false;
  webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback_;
};

// The same, for Rust: let go of, it's released.
class EncoderHoldHandle {
 public:
  explicit EncoderHoldHandle(webrtc::scoped_refptr<EncoderHold> hold)
      : hold_(std::move(hold)) {}
  ~EncoderHoldHandle() { hold_->release(); }
  bool has_caught() const { return hold_->has_caught(); }
  void release() const { hold_->release(); }

 private:
  webrtc::scoped_refptr<EncoderHold> hold_;
};

// TODO(theomonnom): FrameTransformer & FrameEncryptor interface
class RtpSender {
 public:
  RtpSender(
      std::shared_ptr<RtcRuntime> rtc_runtime,
      webrtc::scoped_refptr<webrtc::RtpSenderInterface> sender,
      webrtc::scoped_refptr<webrtc::PeerConnectionInterface> peer_connection);

  bool set_track(std::shared_ptr<MediaStreamTrack> track) const;

  std::shared_ptr<MediaStreamTrack> track() const;

  uint32_t ssrc() const;

  void get_stats(
      rust::Box<SenderContext> ctx,
      rust::Fn<void(rust::Box<SenderContext>, rust::String)> on_stats) const;

  MediaType media_type() const;

  rust::String id() const;

  rust::Vec<rust::String> stream_ids() const;

  void set_streams(const rust::Vec<rust::String>& stream_ids) const;

  rust::Vec<RtpEncodingParameters> init_send_encodings() const;

  RtpParameters get_parameters() const;

  void set_parameters(RtpParameters params) const;

  void set_video_encoder_backend(VideoEncoderBackend backend) const;

  // YAPP patch: whether anything of its track is sent. Not active, nothing handed to the
  // track is taken for it, and what it had taken before has been encoded or dropped by when
  // this comes back: it waits for the encoder.
  void set_active(bool active) const;

  std::shared_ptr<EncoderHoldHandle> hold_encoder() const;

  webrtc::scoped_refptr<webrtc::RtpSenderInterface> rtc_sender() const {
    return sender_;
  }

 private:
  std::shared_ptr<RtcRuntime> rtc_runtime_;
  webrtc::scoped_refptr<webrtc::RtpSenderInterface> sender_;
  webrtc::scoped_refptr<webrtc::PeerConnectionInterface> peer_connection_;
};

static std::shared_ptr<RtpSender> _shared_rtp_sender() {
  return nullptr;  // Ignore
}
}  // namespace livekit_ffi
