#pragma once

#include <cstdint>
#include <optional>

// YAPP: not from upstream. Opening an audio device by its id, with a device module that knows
// it only by its place in the list, as libwebrtc's does on Windows
// (audio_device_core_win.cc): it reads the list anew as it opens, and by then another device
// may have that place. Tested by what `device_by_id_test.cpp` has the compiler check.

namespace livekit_ffi {

/// Where the device `id` is in the list now. None if it isn't there, or for no id.
template <typename Devices, typename Id>
constexpr std::optional<uint16_t> PlaceOf(Devices& devices, const Id& id) {
  if (id == Id()) {
    return std::nullopt;
  }
  for (int i = 0; i < devices.Count(); i++) {
    if (devices.IdAt(static_cast<uint16_t>(i)) == id) {
      return static_cast<uint16_t>(i);
    }
  }
  return std::nullopt;
}

/// Sets up the device `id`, and no other: if its place was another's by the time it was
/// opened, that's closed, and it's tried once more. 0 if it worked.
template <typename Devices, typename Id>
constexpr int32_t OpenById(Devices& devices, const Id& id) {
  for (int tries = 0; tries < 2; tries++) {
    auto place = PlaceOf(devices, id);
    if (!place.has_value()) {
      return -1;
    }
    int32_t opened = devices.Set(*place) == 0 ? devices.Init() : -1;
    if (devices.IdAt(*place) == id) {
      return opened;
    }
    devices.Stop();
  }
  return -1;
}

}  // namespace livekit_ffi
