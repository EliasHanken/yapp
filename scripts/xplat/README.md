# Founder-run cross-platform evidence

There is no hosted CI (founder decision, M0 kickoff), so Windows and Linux evidence comes
from these scripts, run by hand on the founder's machines.

| OS | Command |
|---|---|
| macOS / Linux | `MACHINE=linux-local scripts/xplat/run.sh` |
| Windows (PowerShell 5.1+) | `$env:MACHINE="win-local"; powershell -ExecutionPolicy Bypass -File scripts\xplat\run.ps1` |

Set `SKIP_BENCH=1` to build and test only.

Each run:

1. checks prerequisites and prints the missing ones with install hints;
2. runs `cargo test --workspace` (with Postgres in Docker when Docker is available;
   otherwise `yapp-server` is excluded and the summary says so);
3. runs the Tauri front end's lint, unit tests and type check;
4. builds `yapp-gpui`, `yapp-tauri`, `yapp-bench` and `yapp-cli` in release;
5. builds the frozen benchmark fixture (`yapp-cli fixture build`) and prints its SHA-256;
6. runs `yapp-bench` for both apps: launch ×11, scroll ×5, switch ×5;
7. writes `docs/benchmarks/raw/<machine>/xplat-<stamp>.json` (step results), the
   per-mode reports, the full log and a zip of the log. The log is scrubbed of your home
   path, user name and host name so the folder can be committed.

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
| Node | 26 + pnpm (corepack) | 26 + pnpm | 26 + pnpm |
| Native | Xcode command line tools | `build-essential pkg-config libssl-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev` (Tauri); `libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libvulkan1 mesa-vulkan-drivers libasound2-dev` (GPUI) | Visual Studio Build Tools ("Desktop development with C++"), WebView2 runtime |
| Optional | Docker | Docker | Docker Desktop |

The GPUI package list is taken from Zed's own Linux setup script and has not yet been
verified on a YAPP Linux machine.

## Known limitations

- `run.ps1` has not been run or parsed yet: no PowerShell on the dev Mac. The founder's
  first Windows run is its first test.
- `run.sh` has only been run on macOS so far.
- On Windows, `crates/marks` has no OS process-start time and measures from the app's own
  `marks::init()`. Windows launch times therefore exclude loader and pre-`main` time, and
  are not comparable with macOS or Linux launch times.
- Windows has no reliable cache drop, so only warm launches are reported.
