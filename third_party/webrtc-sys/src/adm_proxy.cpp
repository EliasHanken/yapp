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

#include "livekit/adm_proxy.h"
#include "livekit/capture_processing.h"
#include "livekit/device_by_id.h"

#include <string>

#include "api/audio/audio_device.h"
#include "api/audio/create_audio_device_module.h"
#include "api/make_ref_counted.h"
#include "rtc_base/checks.h"
#include "rtc_base/logging.h"

#if defined(__ANDROID__)
#include <jni.h>
#include "sdk/android/native_api/audio_device_module/audio_device_android.h"
#include "sdk/android/native_api/base/init.h"
#endif

namespace livekit_ffi {

#if defined(WEBRTC_WIN)
namespace {

// YAPP patch: the place libwebrtc's Windows module takes for the default for calls
// (audio_device_core_win.cc, PlayoutDeviceName and RecordingDeviceName).
constexpr uint16_t kDefaultForCalls = static_cast<uint16_t>(-1);

// YAPP patch: the platform ADM's speakers, for `device_by_id.h`. Each look at the list is a new
// one. An id is empty where there's no such device.
struct Speakers {
  webrtc::AudioDeviceModule& adm;

  int Count() { return adm.PlayoutDevices(); }
  std::string IdAt(uint16_t place) {
    char name[webrtc::kAdmMaxDeviceNameSize] = {0};
    char id[webrtc::kAdmMaxGuidSize] = {0};
    return adm.PlayoutDeviceName(place, name, id) == 0 ? id : "";
  }
  int32_t Set(uint16_t place) { return adm.SetPlayoutDevice(place); }
  int32_t Init() { return adm.InitPlayout(); }
  int32_t Stop() { return adm.StopPlayout(); }
};

// YAPP patch: and its microphones.
struct Microphones {
  webrtc::AudioDeviceModule& adm;

  int Count() { return adm.RecordingDevices(); }
  std::string IdAt(uint16_t place) {
    char name[webrtc::kAdmMaxDeviceNameSize] = {0};
    char id[webrtc::kAdmMaxGuidSize] = {0};
    return adm.RecordingDeviceName(place, name, id) == 0 ? id : "";
  }
  int32_t Set(uint16_t place) { return adm.SetRecordingDevice(place); }
  int32_t Init() { return adm.InitRecording(); }
  int32_t Stop() { return adm.StopRecording(); }
};

}  // namespace
#endif

AdmProxy::AdmProxy(const webrtc::Environment& env, webrtc::Thread* worker_thread)
    : env_(env),
      worker_thread_(worker_thread) {
  RTC_DCHECK(worker_thread_);
  // The proxy must be constructed on the worker thread so the synthetic ADM
  // created below binds to it.
  RTC_DCHECK_RUN_ON(worker_thread_);

  // Create the synthetic ADM for synthetic mode. SyntheticAudioDevice pumps
  // the WebRTC audio pipeline without platform audio, allowing FFI callbacks
  // to receive decoded remote audio.
  synthetic_adm_ = webrtc::make_ref_counted<SyntheticAudioDevice>(env_);
  if (synthetic_adm_->Init() != 0) {
    RTC_LOG(LS_ERROR) << "AdmProxy: Failed to initialize synthetic ADM";
  }

  // The Platform ADM is created lazily in EnsurePlatformAdmCreated() on the
  // first AcquirePlatformAdm() call. Applications that never use PlatformAudio
  // never construct the platform ADM at all, so factory creation has no audio
  // side effects beyond the synthetic ADM. On Android laziness is also a hard
  // requirement: CreateAndroidAudioDeviceModule needs JNI (the application
  // context) which may not be initialized when this constructor runs.
  // State that WebRTC or the application configures before the first acquire
  // (audio transport, device selection, channel config) is cached below and
  // replayed onto the fresh ADM.
}

AdmProxy::~AdmProxy() {
  RTC_LOG(LS_VERBOSE) << "AdmProxy::~AdmProxy()";

  // The last reference may be dropped on any thread. Tear down on the worker
  // so the sub ADMs are terminated and destroyed on their owning thread.
  RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (synthetic_adm_) {
      synthetic_adm_->Terminate();
      synthetic_adm_ = nullptr;
    }
    if (platform_adm_) {
      platform_adm_->Terminate();
      platform_adm_ = nullptr;
    }
  });
}

// =============================================================================
// Helper Methods (worker thread only)
// =============================================================================

bool AdmProxy::IsPlatformPlayoutActive() const {
  // Platform playout is active when: ref_count > 0 AND playout explicitly enabled.
  // Otherwise, synthetic mode handles playout via the internal pumping task.
  return platform_adm_ && platform_adm_ref_count_ > 0 && playout_enabled_;
}

webrtc::AudioDeviceModule* AdmProxy::RecordingAdm() const {
  // YAPP patch: no device, whatever else holds.
  if (recording_silent_) {
    return synthetic_adm_.get();
  }
  // Recording only available through platform ADM when enabled.
  // Synthetic mode doesn't support recording (no microphone).
  if (platform_adm_ && platform_adm_ref_count_ > 0 && recording_enabled_) {
    return platform_adm_.get();
  }
  return nullptr;
}

// =============================================================================
// Platform ADM Lifecycle Management
// =============================================================================

bool AdmProxy::EnsurePlatformAdmCreated() {
  if (platform_adm_) {
    return true;  // Already created
  }

  // This runs on the worker thread (see the RTC_RUN_ON annotation), so the
  // fresh ADM binds its sequence checker to the worker thread, exactly as an
  // eagerly constructed one would.
#if defined(__ANDROID__)
  // Use CreateAndroidAudioDeviceModule which properly uses GetAppContext()
  // to get the application context set via ContextUtils.initialize().
  platform_adm_ = webrtc::CreateAndroidAudioDeviceModule(
      env_, webrtc::AudioDeviceModule::kPlatformDefaultAudio);

  if (!platform_adm_) {
    RTC_LOG(LS_ERROR) << "AdmProxy: CreateAndroidAudioDeviceModule returned nullptr. "
                      << "Ensure ContextUtils.initialize() was called.";
    return false;
  }
#else
  platform_adm_ = webrtc::CreateAudioDeviceModule(
      env_, webrtc::AudioDeviceModule::kPlatformDefaultAudio);

  if (!platform_adm_) {
    RTC_LOG(LS_ERROR) << "AdmProxy: CreateAudioDeviceModule returned nullptr";
    return false;
  }
#endif

  int32_t init_result = platform_adm_->Init();
  if (init_result != 0) {
    RTC_LOG(LS_ERROR) << "AdmProxy: Platform ADM Init() failed with error=" << init_result;
    platform_adm_ = nullptr;
    return false;
  }

  // WebRTC registered its audio transport before the ADM existed,
  // pass it along so recorded audio actually reaches the pipeline
  if (audio_transport_) {
    platform_adm_->RegisterAudioCallback(audio_transport_);
  }

  // Re-apply any device selection made before the ADM existed
  if (selected_playout_device_.has_value()) {
    if (auto* index = std::get_if<uint16_t>(&*selected_playout_device_)) {
      platform_adm_->SetPlayoutDevice(*index);
    } else if (std::holds_alternative<WindowsDeviceType>(*selected_playout_device_)) {
      UseDefaultPlayoutDevice();
    }
  }
  if (selected_recording_device_.has_value()) {
    if (auto* index = std::get_if<uint16_t>(&*selected_recording_device_)) {
      platform_adm_->SetRecordingDevice(*index);
    } else if (std::holds_alternative<WindowsDeviceType>(*selected_recording_device_)) {
      UseDefaultRecordingDevice();
    }
  }

  // Re-register an observer set before the ADM existed
  if (audio_observer_) {
    platform_adm_->SetObserver(audio_observer_);
  }

  // Re-apply the channel configuration the voice engine requested at factory
  // init, before the ADM existed
  if (selected_stereo_playout_.has_value()) {
    platform_adm_->SetStereoPlayout(*selected_stereo_playout_);
  }
  if (selected_stereo_recording_.has_value()) {
    platform_adm_->SetStereoRecording(*selected_stereo_recording_);
  }

  return true;
}

bool AdmProxy::AcquirePlatformAdm() {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);

    // Lazily create the Platform ADM on first acquire. Apps that never use
    // PlatformAudio never construct it.
    if (!EnsurePlatformAdmCreated()) {
      RTC_LOG(LS_ERROR) << "AdmProxy::AcquirePlatformAdm() - Failed to create Platform ADM";
      return false;
    }

    int old_ref_count = platform_adm_ref_count_;
    platform_adm_ref_count_++;

    // If this is the first acquisition and playout/recording is enabled,
    // we may need to switch from synthetic mode to platform ADM
    if (old_ref_count == 0) {
      SwitchPlayoutMode();
      SwitchRecordingAdm();
    }

    return true;
  });
}

void AdmProxy::ReleasePlatformAdm() {
  RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);

    if (platform_adm_ref_count_ <= 0) {
      RTC_LOG(LS_WARNING) << "AdmProxy::ReleasePlatformAdm() called with ref_count="
                          << platform_adm_ref_count_;
      return;
    }

    platform_adm_ref_count_--;

    // If ref_count reaches 0, switch back from platform ADM to synthetic mode
    // Note: We do NOT terminate the Platform ADM - it stays alive until destructor.
    // This avoids iOS KVO race conditions from re-creating the ADM.
    if (platform_adm_ref_count_ == 0) {
      SwitchPlayoutMode();
      SwitchRecordingAdm();
    }
  });
}

int AdmProxy::platform_adm_ref_count() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    return platform_adm_ref_count_;
  });
}

bool AdmProxy::is_platform_adm_active() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    return platform_adm_ != nullptr && platform_adm_ref_count_ > 0;
  });
}

// =============================================================================
// Recording/Playout Control
// =============================================================================

void AdmProxy::set_recording_enabled(bool enabled) {
  RunOnWorker([this, enabled] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (recording_enabled_ == enabled) {
      return;
    }
    recording_enabled_ = enabled;
    SwitchRecordingAdm();
  });
}

bool AdmProxy::recording_enabled() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    return recording_enabled_;
  });
}

// YAPP patch
void AdmProxy::set_recording_silent(bool silent) {
  RunOnWorker([this, silent] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (recording_silent_ == silent) {
      return;
    }
    recording_silent_ = silent;
    SwitchRecordingAdm();
  });
}

// YAPP patch
bool AdmProxy::recording_silent() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    return recording_silent_;
  });
}

// YAPP patch
bool AdmProxy::playout_asked() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    return playout_asked_;
  });
}

// YAPP patch
bool AdmProxy::recording_asked() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    return recording_asked_;
  });
}

void AdmProxy::set_playout_enabled(bool enabled) {
  RunOnWorker([this, enabled] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (playout_enabled_ == enabled) {
      return;
    }
    playout_enabled_ = enabled;
    SwitchPlayoutMode();
  });
}

bool AdmProxy::playout_enabled() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    return playout_enabled_;
  });
}

// =============================================================================
// Mode Switching Helpers (worker thread only)
// =============================================================================

void AdmProxy::SwitchPlayoutMode() {
  if (!playing_) return;

  if (IsPlatformPlayoutActive()) {
    // Switch to platform mode - stop synthetic, start platform ADM
    if (synthetic_adm_) {
      synthetic_adm_->StopPlayout();
    }
    if (platform_adm_) {
      InitPlatformPlayout();
      platform_adm_->StartPlayout();
    }
  } else {
    // Switch to synthetic mode - stop platform ADM, start synthetic ADM
    if (platform_adm_) {
      platform_adm_->StopPlayout();
    }
    if (synthetic_adm_) {
      synthetic_adm_->StartPlayout();
    }
  }
}

void AdmProxy::SwitchRecordingAdm() {
  if (!recording_) return;

  // Stop platform ADM recording (only one that supports recording)
  if (platform_adm_) platform_adm_->StopRecording();
  // YAPP patch: and the silence in its place.
  if (synthetic_adm_) synthetic_adm_->StopRecording();

  // Start if new ADM supports recording
  auto* adm = RecordingAdm();
  if (adm) {
    if (adm == platform_adm_.get()) {
      InitPlatformRecording();
    } else {
      adm->InitRecording();
    }
    adm->StartRecording();
  } else {
    recording_ = false;
  }
}

// YAPP patch: Windows takes a stream on a device it was asked for as "the default for calls"
// for a call, and turns every other program down, or off, while it lasts; and from then on it
// takes all this process plays for one. The same device taken from the list isn't counted.
int32_t AdmProxy::UseDefaultPlayoutDevice() {
#if defined(WEBRTC_WIN)
  Speakers speakers{*platform_adm_};
  auto device = PlaceOf(speakers, speakers.IdAt(kDefaultForCalls));
  if (device.has_value()) {
    return platform_adm_->SetPlayoutDevice(*device);
  }
  return platform_adm_->SetPlayoutDevice(WindowsDeviceType::kDefaultDevice);
#else
  return platform_adm_->SetPlayoutDevice(
      std::get<WindowsDeviceType>(*selected_playout_device_));
#endif
}

int32_t AdmProxy::UseDefaultRecordingDevice() {
#if defined(WEBRTC_WIN)
  Microphones microphones{*platform_adm_};
  auto device = PlaceOf(microphones, microphones.IdAt(kDefaultForCalls));
  if (device.has_value()) {
    return platform_adm_->SetRecordingDevice(*device);
  }
  return platform_adm_->SetRecordingDevice(WindowsDeviceType::kDefaultDevice);
#else
  return platform_adm_->SetRecordingDevice(
      std::get<WindowsDeviceType>(*selected_recording_device_));
#endif
}

// YAPP patch: which device is the default, and where it or a picked one is in the list, may have
// changed since it was chosen, and may do so as it opens (`device_by_id.h`).
int32_t AdmProxy::InitPlatformPlayout() {
#if defined(WEBRTC_WIN)
  if (!platform_adm_->PlayoutIsInitialized() && selected_playout_device_.has_value()) {
    Speakers speakers{*platform_adm_};
    if (auto* id = std::get_if<std::string>(&*selected_playout_device_)) {
      return OpenById(speakers, *id);
    }
    if (std::holds_alternative<WindowsDeviceType>(*selected_playout_device_)) {
      auto id = speakers.IdAt(kDefaultForCalls);
      if (PlaceOf(speakers, id).has_value()) {
        return OpenById(speakers, id);
      }
      UseDefaultPlayoutDevice();
    }
  }
#endif
  return platform_adm_->InitPlayout();
}

int32_t AdmProxy::InitPlatformRecording() {
#if defined(WEBRTC_WIN)
  if (!platform_adm_->RecordingIsInitialized() && selected_recording_device_.has_value()) {
    Microphones microphones{*platform_adm_};
    if (auto* id = std::get_if<std::string>(&*selected_recording_device_)) {
      return OpenById(microphones, *id);
    }
    if (std::holds_alternative<WindowsDeviceType>(*selected_recording_device_)) {
      auto id = microphones.IdAt(kDefaultForCalls);
      if (PlaceOf(microphones, id).has_value()) {
        return OpenById(microphones, id);
      }
      UseDefaultRecordingDevice();
    }
  }
#endif
  return platform_adm_->InitRecording();
}

// =============================================================================
// AudioDeviceModule Interface Implementation
// =============================================================================

int32_t AdmProxy::ActiveAudioLayer(AudioLayer* audioLayer) const {
  return RunOnWorker([this, audioLayer] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->ActiveAudioLayer(audioLayer);
    }
    *audioLayer = AudioLayer::kDummyAudio;
    return 0;
  });
}

int32_t AdmProxy::CountingTransport::RecordedDataIsAvailable(
    const void* samples,
    size_t count,
    size_t bytes_per_sample,
    size_t channels,
    uint32_t rate,
    uint32_t delay_ms,
    int32_t drift,
    uint32_t level,
    bool key_pressed,
    uint32_t& new_level) {
  RecordedInHand in_hand;
  webrtc::AudioTransport* to = to_;
  return to ? to->RecordedDataIsAvailable(samples, count, bytes_per_sample,
                                          channels, rate, delay_ms, drift,
                                          level, key_pressed, new_level)
            : 0;
}

int32_t AdmProxy::CountingTransport::RecordedDataIsAvailable(
    const void* samples,
    size_t count,
    size_t bytes_per_sample,
    size_t channels,
    uint32_t rate,
    uint32_t delay_ms,
    int32_t drift,
    uint32_t level,
    bool key_pressed,
    uint32_t& new_level,
    std::optional<int64_t> captured_ns) {
  RecordedInHand in_hand;
  webrtc::AudioTransport* to = to_;
  return to ? to->RecordedDataIsAvailable(
                  samples, count, bytes_per_sample, channels, rate, delay_ms,
                  drift, level, key_pressed, new_level, captured_ns)
            : 0;
}

int32_t AdmProxy::CountingTransport::NeedMorePlayData(size_t count,
                                                      size_t bytes_per_sample,
                                                      size_t channels,
                                                      uint32_t rate,
                                                      void* samples,
                                                      size_t& out,
                                                      int64_t* elapsed_ms,
                                                      int64_t* ntp_ms) {
  webrtc::AudioTransport* to = to_;
  if (!to) {
    out = 0;
    return -1;
  }
  return to->NeedMorePlayData(count, bytes_per_sample, channels, rate, samples,
                              out, elapsed_ms, ntp_ms);
}

void AdmProxy::CountingTransport::PullRenderData(int bits_per_sample,
                                                 int rate,
                                                 size_t channels,
                                                 size_t frames,
                                                 void* data,
                                                 int64_t* elapsed_ms,
                                                 int64_t* ntp_ms) {
  if (webrtc::AudioTransport* to = to_) {
    to->PullRenderData(bits_per_sample, rate, channels, frames, data,
                       elapsed_ms, ntp_ms);
  }
}

int32_t AdmProxy::RegisterAudioCallback(webrtc::AudioTransport* transport) {
  return RunOnWorker([this, transport] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    counting_transport_.set(transport);
    audio_transport_ = transport ? &counting_transport_ : nullptr;

    // Register with both ADMs so they're ready when we switch modes
    if (synthetic_adm_) {
      synthetic_adm_->RegisterAudioCallback(audio_transport_);
    }
    if (platform_adm_) {
      platform_adm_->RegisterAudioCallback(audio_transport_);
    }
    return 0;
  });
}

int32_t AdmProxy::Init() {
  // Init is a no-op - the sub ADMs are initialized at creation time
  return 0;
}

int32_t AdmProxy::Terminate() {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    int32_t result = 0;
    if (synthetic_adm_) {
      result = synthetic_adm_->Terminate();
    }
    if (platform_adm_) {
      int32_t platform_result = platform_adm_->Terminate();
      if (result == 0) result = platform_result;
    }
    return result;
  });
}

bool AdmProxy::Initialized() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    // We're initialized if at least one ADM is initialized
    bool synthetic_init = synthetic_adm_ && synthetic_adm_->Initialized();
    bool platform_init = platform_adm_ && platform_adm_->Initialized();
    return synthetic_init || platform_init;
  });
}

int16_t AdmProxy::PlayoutDevices() {
  // In synthetic mode, there are no platform devices
  return WithPlatformAdm<int16_t>(0, [](webrtc::AudioDeviceModule& adm) {
    return adm.PlayoutDevices();
  });
}

int16_t AdmProxy::RecordingDevices() {
  // In synthetic mode, there are no platform devices
  return WithPlatformAdm<int16_t>(0, [](webrtc::AudioDeviceModule& adm) {
    return adm.RecordingDevices();
  });
}

int32_t AdmProxy::PlayoutDeviceName(uint16_t index,
                                    char name[webrtc::kAdmMaxDeviceNameSize],
                                    char guid[webrtc::kAdmMaxGuidSize]) {
  return WithPlatformAdm<int32_t>(-1, [&](webrtc::AudioDeviceModule& adm) {
    return adm.PlayoutDeviceName(index, name, guid);
  });
}

int32_t AdmProxy::RecordingDeviceName(uint16_t index,
                                      char name[webrtc::kAdmMaxDeviceNameSize],
                                      char guid[webrtc::kAdmMaxGuidSize]) {
  return WithPlatformAdm<int32_t>(-1, [&](webrtc::AudioDeviceModule& adm) {
    return adm.RecordingDeviceName(index, name, guid);
  });
}

int32_t AdmProxy::SetPlayoutDevice(uint16_t index) {
  return RunOnWorker([this, index] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    selected_playout_device_ = DeviceSelection(index);
    if (platform_adm_) {
      return platform_adm_->SetPlayoutDevice(index);
    }
    return 0;
  });
}

int32_t AdmProxy::SetPlayoutDevice(WindowsDeviceType device) {
  return RunOnWorker([this, device] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    selected_playout_device_ = DeviceSelection(device);
    if (platform_adm_) {
      return UseDefaultPlayoutDevice();
    }
    return 0;
  });
}

int32_t AdmProxy::SetRecordingDevice(uint16_t index) {
  return RunOnWorker([this, index] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    selected_recording_device_ = DeviceSelection(index);
    if (platform_adm_) {
      return platform_adm_->SetRecordingDevice(index);
    }
    return 0;
  });
}

int32_t AdmProxy::SetRecordingDevice(WindowsDeviceType device) {
  return RunOnWorker([this, device] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    selected_recording_device_ = DeviceSelection(device);
    if (platform_adm_) {
      return UseDefaultRecordingDevice();
    }
    return 0;
  });
}

#if defined(WEBRTC_WIN)
// YAPP patch
int32_t AdmProxy::PickPlayoutDevice(const std::string& id) {
  return RunOnWorker([this, &id] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    selected_playout_device_ = DeviceSelection(id);
    if (!platform_adm_) {
      return 0;
    }
    Speakers speakers{*platform_adm_};
    auto place = PlaceOf(speakers, id);
    return place.has_value() ? speakers.Set(*place) : -1;
  });
}

// YAPP patch
int32_t AdmProxy::PickRecordingDevice(const std::string& id) {
  return RunOnWorker([this, &id] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    selected_recording_device_ = DeviceSelection(id);
    if (!platform_adm_) {
      return 0;
    }
    Microphones microphones{*platform_adm_};
    auto place = PlaceOf(microphones, id);
    return place.has_value() ? microphones.Set(*place) : -1;
  });
}
#endif

int32_t AdmProxy::PlayoutIsAvailable(bool* available) {
  return RunOnWorker([this, available] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->PlayoutIsAvailable(available);
    }
    *available = true;  // Synthetic playout is always available
    return 0;
  });
}

int32_t AdmProxy::InitPlayout() {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    playout_asked_ = true;  // YAPP patch
    if (IsPlatformPlayoutActive()) {
      return InitPlatformPlayout();
    }
    // Synthetic mode
    if (synthetic_adm_) {
      return synthetic_adm_->InitPlayout();
    }
    return -1;
  });
}

bool AdmProxy::PlayoutIsInitialized() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (IsPlatformPlayoutActive()) {
      return platform_adm_->PlayoutIsInitialized();
    }
    // Synthetic mode
    return synthetic_adm_ && synthetic_adm_->PlayoutIsInitialized();
  });
}

int32_t AdmProxy::RecordingIsAvailable(bool* available) {
  return RunOnWorker([this, available] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->RecordingIsAvailable(available);
    }
    *available = false;  // Recording not available in synthetic mode
    return 0;
  });
}

int32_t AdmProxy::InitRecording() {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    recording_asked_ = true;  // YAPP patch
    auto* adm = RecordingAdm();
    if (!adm) {
      // Recording not available (no platform ADM or recording disabled)
      // Return success to avoid breaking WebRTC's initialization flow
      return 0;
    }
    return adm == platform_adm_.get() ? InitPlatformRecording() : adm->InitRecording();
  });
}

bool AdmProxy::RecordingIsInitialized() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    auto* adm = RecordingAdm();
    if (adm) {
      return adm->RecordingIsInitialized();
    }
    return false;  // Recording not available
  });
}

int32_t AdmProxy::StartPlayout() {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    playout_asked_ = true;  // YAPP patch
    playing_ = true;

    if (IsPlatformPlayoutActive()) {
      return platform_adm_->StartPlayout();
    }
    // Synthetic mode
    if (synthetic_adm_) {
      return synthetic_adm_->StartPlayout();
    }
    return -1;
  });
}

int32_t AdmProxy::StopPlayout() {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    playout_asked_ = false;  // YAPP patch
    playing_ = false;

    // Stop both ADMs
    if (synthetic_adm_) {
      synthetic_adm_->StopPlayout();
    }
    if (platform_adm_) {
      platform_adm_->StopPlayout();
    }
    return 0;
  });
}

bool AdmProxy::Playing() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (IsPlatformPlayoutActive()) {
      return platform_adm_->Playing();
    }
    return synthetic_adm_ && synthetic_adm_->Playing();
  });
}

int32_t AdmProxy::StartRecording() {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    recording_asked_ = true;  // YAPP patch
    auto* adm = RecordingAdm();
    if (!adm) {
      // Recording not available - return success to avoid breaking WebRTC
      return 0;
    }
    recording_ = true;
    return adm->StartRecording();
  });
}

int32_t AdmProxy::StopRecording() {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    recording_asked_ = false;  // YAPP patch
    recording_ = false;

    auto* adm = RecordingAdm();
    if (adm) {
      return adm->StopRecording();
    }
    return 0;
  });
}

bool AdmProxy::Recording() const {
  return RunOnWorker([this] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    auto* adm = RecordingAdm();
    if (adm) {
      return adm->Recording();
    }
    return false;
  });
}

int32_t AdmProxy::InitSpeaker() {
  return WithPlatformAdm<int32_t>(0, [](webrtc::AudioDeviceModule& adm) {
    return adm.InitSpeaker();
  });
}

bool AdmProxy::SpeakerIsInitialized() const {
  return WithPlatformAdm<bool>(true, [](webrtc::AudioDeviceModule& adm) {
    return adm.SpeakerIsInitialized();
  });
}

int32_t AdmProxy::InitMicrophone() {
  return WithPlatformAdm<int32_t>(0, [](webrtc::AudioDeviceModule& adm) {
    return adm.InitMicrophone();
  });
}

bool AdmProxy::MicrophoneIsInitialized() const {
  return WithPlatformAdm<bool>(false, [](webrtc::AudioDeviceModule& adm) {
    return adm.MicrophoneIsInitialized();
  });
}

int32_t AdmProxy::SpeakerVolumeIsAvailable(bool* available) {
  return RunOnWorker([this, available] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->SpeakerVolumeIsAvailable(available);
    }
    *available = false;
    return 0;
  });
}

int32_t AdmProxy::SetSpeakerVolume(uint32_t volume) {
  return WithPlatformAdm<int32_t>(-1, [volume](webrtc::AudioDeviceModule& adm) {
    return adm.SetSpeakerVolume(volume);
  });
}

int32_t AdmProxy::SpeakerVolume(uint32_t* volume) const {
  return WithPlatformAdm<int32_t>(-1, [volume](webrtc::AudioDeviceModule& adm) {
    return adm.SpeakerVolume(volume);
  });
}

int32_t AdmProxy::MaxSpeakerVolume(uint32_t* maxVolume) const {
  return WithPlatformAdm<int32_t>(-1, [maxVolume](webrtc::AudioDeviceModule& adm) {
    return adm.MaxSpeakerVolume(maxVolume);
  });
}

int32_t AdmProxy::MinSpeakerVolume(uint32_t* minVolume) const {
  return WithPlatformAdm<int32_t>(-1, [minVolume](webrtc::AudioDeviceModule& adm) {
    return adm.MinSpeakerVolume(minVolume);
  });
}

int32_t AdmProxy::MicrophoneVolumeIsAvailable(bool* available) {
  return RunOnWorker([this, available] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->MicrophoneVolumeIsAvailable(available);
    }
    *available = false;
    return 0;
  });
}

int32_t AdmProxy::SetMicrophoneVolume(uint32_t volume) {
  return WithPlatformAdm<int32_t>(-1, [volume](webrtc::AudioDeviceModule& adm) {
    return adm.SetMicrophoneVolume(volume);
  });
}

int32_t AdmProxy::MicrophoneVolume(uint32_t* volume) const {
  return WithPlatformAdm<int32_t>(-1, [volume](webrtc::AudioDeviceModule& adm) {
    return adm.MicrophoneVolume(volume);
  });
}

int32_t AdmProxy::MaxMicrophoneVolume(uint32_t* maxVolume) const {
  return WithPlatformAdm<int32_t>(-1, [maxVolume](webrtc::AudioDeviceModule& adm) {
    return adm.MaxMicrophoneVolume(maxVolume);
  });
}

int32_t AdmProxy::MinMicrophoneVolume(uint32_t* minVolume) const {
  return WithPlatformAdm<int32_t>(-1, [minVolume](webrtc::AudioDeviceModule& adm) {
    return adm.MinMicrophoneVolume(minVolume);
  });
}

int32_t AdmProxy::SpeakerMuteIsAvailable(bool* available) {
  return RunOnWorker([this, available] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->SpeakerMuteIsAvailable(available);
    }
    *available = false;
    return 0;
  });
}

int32_t AdmProxy::SetSpeakerMute(bool enable) {
  return WithPlatformAdm<int32_t>(-1, [enable](webrtc::AudioDeviceModule& adm) {
    return adm.SetSpeakerMute(enable);
  });
}

int32_t AdmProxy::SpeakerMute(bool* enabled) const {
  return WithPlatformAdm<int32_t>(-1, [enabled](webrtc::AudioDeviceModule& adm) {
    return adm.SpeakerMute(enabled);
  });
}

int32_t AdmProxy::MicrophoneMuteIsAvailable(bool* available) {
  return RunOnWorker([this, available] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->MicrophoneMuteIsAvailable(available);
    }
    *available = false;
    return 0;
  });
}

int32_t AdmProxy::SetMicrophoneMute(bool enable) {
  return WithPlatformAdm<int32_t>(-1, [enable](webrtc::AudioDeviceModule& adm) {
    return adm.SetMicrophoneMute(enable);
  });
}

int32_t AdmProxy::MicrophoneMute(bool* enabled) const {
  return WithPlatformAdm<int32_t>(-1, [enabled](webrtc::AudioDeviceModule& adm) {
    return adm.MicrophoneMute(enabled);
  });
}

int32_t AdmProxy::StereoPlayoutIsAvailable(bool* available) const {
  return RunOnWorker([this, available] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->StereoPlayoutIsAvailable(available);
    }
    *available = true;
    return 0;
  });
}

int32_t AdmProxy::SetStereoPlayout(bool enable) {
  return RunOnWorker([this, enable] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    // Stored so a selection made before the Platform ADM exists can be
    // re-applied once it is created
    selected_stereo_playout_ = enable;
    if (platform_adm_) {
      return platform_adm_->SetStereoPlayout(enable);
    }
    return 0;
  });
}

int32_t AdmProxy::StereoPlayout(bool* enabled) const {
  return RunOnWorker([this, enabled] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->StereoPlayout(enabled);
    }
    // Report a pending pre-acquire configuration, or the default
    *enabled = selected_stereo_playout_.value_or(true);
    return 0;
  });
}

int32_t AdmProxy::StereoRecordingIsAvailable(bool* available) const {
  return RunOnWorker([this, available] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->StereoRecordingIsAvailable(available);
    }
    *available = false;
    return 0;
  });
}

int32_t AdmProxy::SetStereoRecording(bool enable) {
  return RunOnWorker([this, enable] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    // Stored so a selection made before the Platform ADM exists can be
    // re-applied once it is created
    selected_stereo_recording_ = enable;
    if (platform_adm_) {
      return platform_adm_->SetStereoRecording(enable);
    }
    return 0;
  });
}

int32_t AdmProxy::StereoRecording(bool* enabled) const {
  return RunOnWorker([this, enabled] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (platform_adm_) {
      return platform_adm_->StereoRecording(enabled);
    }
    // Report a pending pre-acquire configuration, or the default
    *enabled = selected_stereo_recording_.value_or(false);
    return 0;
  });
}

int32_t AdmProxy::PlayoutDelay(uint16_t* delayMS) const {
  return RunOnWorker([this, delayMS] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    if (IsPlatformPlayoutActive()) {
      return platform_adm_->PlayoutDelay(delayMS);
    }
    if (synthetic_adm_) {
      return synthetic_adm_->PlayoutDelay(delayMS);
    }
    *delayMS = 0;
    return 0;
  });
}

bool AdmProxy::BuiltInAECIsAvailable() const {
  return WithPlatformAdm<bool>(false, [](webrtc::AudioDeviceModule& adm) {
    return adm.BuiltInAECIsAvailable();
  });
}

bool AdmProxy::BuiltInAGCIsAvailable() const {
  return WithPlatformAdm<bool>(false, [](webrtc::AudioDeviceModule& adm) {
    return adm.BuiltInAGCIsAvailable();
  });
}

bool AdmProxy::BuiltInNSIsAvailable() const {
  return WithPlatformAdm<bool>(false, [](webrtc::AudioDeviceModule& adm) {
    return adm.BuiltInNSIsAvailable();
  });
}

int32_t AdmProxy::EnableBuiltInAEC(bool enable) {
  return WithPlatformAdm<int32_t>(-1, [enable](webrtc::AudioDeviceModule& adm) {
    return adm.EnableBuiltInAEC(enable);
  });
}

int32_t AdmProxy::EnableBuiltInAGC(bool enable) {
  return WithPlatformAdm<int32_t>(-1, [enable](webrtc::AudioDeviceModule& adm) {
    return adm.EnableBuiltInAGC(enable);
  });
}

int32_t AdmProxy::EnableBuiltInNS(bool enable) {
  return WithPlatformAdm<int32_t>(-1, [enable](webrtc::AudioDeviceModule& adm) {
    return adm.EnableBuiltInNS(enable);
  });
}

#if defined(WEBRTC_IOS)
int AdmProxy::GetPlayoutAudioParameters(webrtc::AudioParameters* params) const {
  return WithPlatformAdm<int>(-1, [params](webrtc::AudioDeviceModule& adm) {
    return adm.GetPlayoutAudioParameters(params);
  });
}

int AdmProxy::GetRecordAudioParameters(webrtc::AudioParameters* params) const {
  return WithPlatformAdm<int>(-1, [params](webrtc::AudioDeviceModule& adm) {
    return adm.GetRecordAudioParameters(params);
  });
}
#endif

int32_t AdmProxy::SetObserver(webrtc::AudioDeviceObserver* observer) {
  return RunOnWorker([this, observer] {
    RTC_DCHECK_RUN_ON(worker_thread_);
    // Stored (including nullptr to clear) so a registration made before the
    // Platform ADM exists is re-applied once it is created
    audio_observer_ = observer;
    if (platform_adm_) {
      return platform_adm_->SetObserver(observer);
    }
    return 0;
  });
}

}  // namespace livekit_ffi
