// YAPP: not from upstream. Tests of `device_by_id.h`, run by the compiler: a build where one
// fails stops. No libwebrtc here, and nothing of it is left in the library.

#include "livekit/device_by_id.h"

#include <array>

namespace livekit_ffi {
namespace {

constexpr int kHeadset = 1;
constexpr int kLaptop = 2;
constexpr int kNew = 3;

/// Three places, of which the devices take the first; another connects, ahead of them, just
/// before each of the next `connects` openings.
struct Pretend {
  std::array<int, 3> list = {};
  int connects = 0;
  int place = -1;
  int open = 0;
  int inits = 0;
  bool refuses = false;

  constexpr int Count() const {
    int count = 0;
    for (int id : list) count += id != 0;
    return count;
  }
  constexpr int IdAt(uint16_t i) const { return i < Count() ? list[i] : 0; }
  constexpr int32_t Set(uint16_t i) {
    place = i;
    return 0;
  }
  constexpr int32_t Init() {
    inits++;
    if (connects > 0) {
      connects--;
      list = {kNew + connects, list[0], list[1]};
    }
    open = refuses ? 0 : IdAt(static_cast<uint16_t>(place));
    return open != 0 ? 0 : -1;
  }
  constexpr int32_t Stop() {
    open = 0;
    return 0;
  }
};

constexpr bool Opens(Pretend devices, int id, int32_t result, int open, int inits) {
  return OpenById(devices, id) == result && devices.open == open && devices.inits == inits;
}

static_assert(Opens({.list = {kHeadset, kLaptop}}, kLaptop, 0, kLaptop, 1), "by its id");
static_assert(Opens({.list = {kLaptop}, .connects = 1}, kLaptop, 0, kLaptop, 2),
              "another took its place as it opened: once more");
static_assert(Opens({.list = {kLaptop}, .connects = 2}, kLaptop, -1, 0, 2),
              "and again: then none is open rather than the wrong one");
static_assert(Opens({.list = {kLaptop}}, kHeadset, -1, 0, 0),
              "one that's away isn't replaced by whatever has its place");
static_assert(Opens({.list = {kLaptop}}, 0, -1, 0, 0), "no id is no device");
static_assert(Opens({.list = {kLaptop}, .refuses = true}, kLaptop, -1, 0, 1),
              "one that won't open is tried once here");

}  // namespace
}  // namespace livekit_ffi
