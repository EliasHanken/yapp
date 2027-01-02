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

#include "livekit/own_h264.h"

#include <algorithm>
#include <cmath>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "absl/strings/match.h"
#include "api/video/encoded_image.h"
#include "api/video/i420_buffer.h"
#include "api/video_codecs/video_encoder_software_fallback_wrapper.h"
#include "common_video/h264/h264_bitstream_parser.h"
#include "modules/video_coding/include/video_codec_interface.h"
#include "modules/video_coding/include/video_error_codes.h"
#include "webrtc-sys/src/own_h264.rs.h"

namespace livekit_ffi {
namespace {

void Say(const std::string& what) {
  say_own_h264(rust::Str(what.data(), what.size()));
}

class OwnH264Encoder final : public webrtc::VideoEncoder {
 public:
  int InitEncode(const webrtc::VideoCodec* codec, const Settings&) override {
    Release();
    if (!codec || codec->codecType != webrtc::kVideoCodecH264 ||
        codec->mode != webrtc::VideoCodecMode::kScreensharing ||
        codec->numberOfSimulcastStreams > 1 || codec->width % 2 ||
        codec->height % 2) {
      Say(codec ? "own H.264: not for type " +
                      std::to_string(static_cast<int>(codec->codecType)) +
                      ", mode " + std::to_string(static_cast<int>(codec->mode)) +
                      ", " + std::to_string(codec->numberOfSimulcastStreams) +
                      " streams, " + std::to_string(codec->width) + "x" +
                      std::to_string(codec->height)
                : "own H.264: no codec given");
      return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }
    width_ = codec->width;
    height_ = codec->height;
    const H264Wanted wanted{
        .width = codec->width,
        .height = codec->height,
        .fps = std::max<uint32_t>(codec->maxFramerate, 1),
        .start_bps = codec->startBitrate * 1000,
        .max_bps = codec->maxBitrate * 1000,
        .goes_on = opened_before_,
        .owes_ms = owed_ms_,
    };
    auto encoder = open_own_h264(wanted);
    if (!encoder->is_open()) {
      return WEBRTC_VIDEO_CODEC_ERROR;
    }
    encoder_.emplace(std::move(encoder));
    opened_before_ = true;
    return WEBRTC_VIDEO_CODEC_OK;
  }

  int32_t RegisterEncodeCompleteCallback(
      webrtc::EncodedImageCallback* callback) override {
    callback_ = callback;
    return WEBRTC_VIDEO_CODEC_OK;
  }

  int32_t Release() override {
    if (encoder_) {
      owed_ms_ = (*encoder_)->owes_ms();
    }
    encoder_.reset();
    return WEBRTC_VIDEO_CODEC_OK;
  }

  void SetRates(const RateControlParameters& rates) override {
    if (encoder_) {
      const double fps = rates.framerate_fps;
      (*encoder_)->set_rates(rates.bitrate.get_sum_bps(),
                             std::isfinite(fps) ? fps : 0.0);
    }
  }

  int32_t Encode(
      const webrtc::VideoFrame& frame,
      const std::vector<webrtc::VideoFrameType>* frame_types) override {
    if (!encoder_ || !callback_) {
      return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }
    const auto asked = frame_types && !frame_types->empty()
                           ? frame_types->front()
                           : webrtc::VideoFrameType::kVideoFrameDelta;
    if (asked == webrtc::VideoFrameType::kEmptyFrame) {
      return WEBRTC_VIDEO_CODEC_NO_OUTPUT;
    }
    const auto picture = frame.video_frame_buffer()->ToI420();
    if (!picture || picture->width() != width_ ||
        picture->height() != height_) {
      return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    }
    // Up to the end of its last row: a part of a larger picture has no more.
    const auto plane = [](const uint8_t* data, int stride, int width,
                          int rows) {
      return rust::Slice<const uint8_t>(
          data, static_cast<size_t>(stride) * (rows - 1) + width);
    };
    const int chroma_width = picture->ChromaWidth();
    const int chroma_rows = picture->ChromaHeight();
    const H264Picture planes{
        .y = plane(picture->DataY(), picture->StrideY(), width_, height_),
        .u = plane(picture->DataU(), picture->StrideU(), chroma_width,
                   chroma_rows),
        .v = plane(picture->DataV(), picture->StrideV(), chroma_width,
                   chroma_rows),
        .stride_y = static_cast<size_t>(picture->StrideY()),
        .stride_u = static_cast<size_t>(picture->StrideU()),
        .stride_v = static_cast<size_t>(picture->StrideV()),
    };
    switch ((*encoder_)->encode(
        planes, asked == webrtc::VideoFrameType::kVideoFrameKey)) {
      case H264Outcome::Coded:
        Send(frame, false);
        return WEBRTC_VIDEO_CODEC_OK;
      case H264Outcome::CodedKeyFrame:
        Send(frame, true);
        return WEBRTC_VIDEO_CODEC_OK;
      case H264Outcome::Skipped:
        callback_->OnFrameDropped(frame.rtp_timestamp(), /*spatial_id=*/0,
                                  /*is_end_of_temporal_unit=*/true);
        return WEBRTC_VIDEO_CODEC_OK;
      default:
        // The software encoder gets this very picture.
        return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    }
  }

  EncoderInfo GetEncoderInfo() const override {
    EncoderInfo info;
    info.implementation_name = "OwnH264";
    info.is_hardware_accelerated = true;
    info.supports_native_handle = false;
    // So that a camera's sizes are still asked for all at once: InitEncode()
    // refuses them, and the software encoder gets them as it does without us.
    info.supports_simulcast = true;
    // It leaves pictures out by itself when they'd be too much.
    info.has_trusted_rate_controller = true;
    info.scaling_settings = ScalingSettings::kOff;
    info.preferred_pixel_formats = {webrtc::VideoFrameBuffer::Type::kI420};
    return info;
  }

 private:
  void Send(const webrtc::VideoFrame& frame, bool is_key_frame) {
    const auto coded = (*encoder_)->coded();
    webrtc::EncodedImage image;
    image.SetEncodedData(
        webrtc::EncodedImageBuffer::Create(coded.data(), coded.size()));
    image._encodedWidth = width_;
    image._encodedHeight = height_;
    image.SetRtpTimestamp(frame.rtp_timestamp());
    image.SetColorSpace(frame.color_space());
    image.ntp_time_ms_ = frame.ntp_time_ms();
    image.capture_time_ms_ = frame.render_time_ms();
    image.rotation_ = frame.rotation();
    image.content_type_ = webrtc::VideoContentType::SCREENSHARE;
    image._frameType = is_key_frame ? webrtc::VideoFrameType::kVideoFrameKey
                                    : webrtc::VideoFrameType::kVideoFrameDelta;
    parser_.ParseBitstream(image);
    image.qp_ = parser_.GetLastSliceQp().value_or(-1);

    webrtc::CodecSpecificInfo info;
    info.codecType = webrtc::kVideoCodecH264;
    auto& h264 = info.codecSpecific.H264;
    h264.packetization_mode = webrtc::H264PacketizationMode::NonInterleaved;
    h264.temporal_idx = webrtc::kNoTemporalIdx;
    h264.idr_frame = is_key_frame;
    h264.base_layer_sync = false;
    callback_->OnEncodedImage(image, &info);
  }

  std::optional<rust::Box<H264EncoderWrapper>> encoder_;
  webrtc::EncodedImageCallback* callback_ = nullptr;
  webrtc::H264BitstreamParser parser_;
  int width_ = 0;
  int height_ = 0;
  // Kept when it's opened anew, as for another size of the same share.
  bool opened_before_ = false;
  uint32_t owed_ms_ = 0;
};

}  // namespace

void SayAskedFor(const webrtc::SdpVideoFormat& format) {
  Say("an encoder is asked for: " + format.ToString());
}

std::unique_ptr<webrtc::VideoEncoder> WithOwnH264(
    const webrtc::Environment& env,
    const webrtc::SdpVideoFormat& format,
    std::unique_ptr<webrtc::VideoEncoder> software) {
  // A whole picture goes in one unit, which only this mode may cut up.
  const auto mode = format.parameters.find("packetization-mode");
  if (!software || !absl::EqualsIgnoreCase(format.name, "H264")) {
    return software;
  }
  if (mode == format.parameters.end() || mode->second != "1") {
    Say("own H.264: not without packetization-mode=1");
    return software;
  }
  return webrtc::CreateVideoEncoderSoftwareFallbackWrapper(
      env, std::move(software), std::make_unique<OwnH264Encoder>(),
      /*prefer_temporal_support=*/false);
}

}  // namespace livekit_ffi
