# Measuring on a real computer

Builds, lints and tests on Windows and Linux run in CI (`.github/workflows/ci.yml`, since
M1). These scripts cover what CI cannot: benchmarks on real hardware, and the manual
checks (IME, screen reader, scaling, X11 vs Wayland). Anyone with such a computer can run them.

| OS | Command |
|---|---|
| macOS / Linux | `MACHINE=linux-local scripts/xplat/run.sh` |
| Windows (PowerShell 5.1+) | `$env:MACHINE="win-local"; powershell -ExecutionPolicy Bypass -File scripts\xplat\run.ps1` |

Set `SKIP_BENCH=1` to build and test only.

Each run:

1. checks prerequisites and prints the missing ones with install hints;
2. fetches LiveKit's prebuilt libwebrtc (voice) with `scripts/libwebrtc.sh`, checked
   against its pinned SHA-256; once, about 1 GB unpacked in `.libwebrtc/`. On Windows
   it runs in Git Bash;
3. runs `cargo test --workspace` (with Postgres in Docker when Docker is available;
   otherwise `yapp-server` is excluded and the summary says so);
4. builds `yapp-gpui`, `yapp-bench` and `yapp-cli` in release (all for speed; what ships is
   `yapp-desktop`, built smaller with `--profile dist`);
5. builds the frozen benchmark fixture (`yapp-cli fixture build`) and prints its SHA-256;
6. runs `yapp-bench` on the desktop app: launch ×11, scroll ×5, switch ×5;
7. writes `docs/benchmarks/raw/<machine>/xplat-<stamp>.json` (step results), the
   per-mode reports, the full log and a zip of the log. The log is scrubbed of your home
   path, user name and host name so the folder can be committed; on Windows also of the
   checkout's path (shown as `<repo>`), in any case and as `C:\x`, `C:/x`, `/c/x` or
   `C:\\x`.

Then fill in [`docs/benchmarks/platform-results-template.md`](../../docs/benchmarks/platform-results-template.md)
for the manual checks the scripts cannot do (IME, screen reader, scaling, X11 vs Wayland),
and commit the folder or send it back.

## Before benchmarking

- Close other apps, connect power, leave the screen unlocked and awake. Frame callbacks
  stop when the screen is locked or the display sleeps, and the benchmarks then time out.
- Record the display's refresh rate and scale factor in the template.
- Linux: record distro, kernel, X11 or Wayland (`$XDG_SESSION_TYPE`), GPU and driver.

## Prerequisites

| | macOS | Linux (Debian/Ubuntu names) | Windows |
|---|---|---|---|
| Rust | rustup (stable) | rustup (stable) | rustup, MSVC toolchain |
| Native | Xcode command line tools | `build-essential pkg-config libssl-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libvulkan1 mesa-vulkan-drivers libasound2-dev` | Visual Studio Build Tools ("Desktop development with C++") |
| Shell | (built in) | (built in) | Git for Windows (Git Bash runs `scripts/libwebrtc.sh`) |
| Optional | Docker | Docker | Docker Desktop |

The GPUI package list is taken from Zed's own Linux setup script and has not yet been
verified on a YAPP Linux machine.

## Known limitations

- `run.ps1` ran on one Windows PC in December 2026
  ([results](../../docs/benchmarks/raw/win-markus/results.md)). `run.sh` has only been run on
  macOS so far, and its Linux package list lacks what voice needs: use the one in
  [development.md](../../docs/development.md#linux-ubuntu-2404).
- On Windows, `crates/marks` has no OS process-start time and measures from the app's own
  `marks::init()`. Windows launch times therefore exclude loader and pre-`main` time, and
  are not comparable with macOS or Linux launch times.
- Windows has no reliable cache drop, so only warm launches are reported.
