# Platform results: win-markus

Filled in from `docs/benchmarks/platform-results-template.md` after running
`scripts/xplat/run.ps1` (issue #63, M1's Windows run #25). The manual checks are not done
yet: they are marked "not run".

## Machine

| Field | Value |
|---|---|
| Machine id | `win-markus` |
| Hardware (CPU, RAM, GPU) | AMD Ryzen 7 9800X3D (8 cores), 32 GB, NVIDIA GeForce RTX 2080 Ti (driver 32.0.16.2147) plus the CPU's AMD Radeon graphics |
| OS and version / build | Windows 11 Pro 10.0.26300; Windows PowerShell 5.1.26100 |
| Linux: distro, kernel, X11 or Wayland, GPU driver | not applicable |
| Display: resolution, refresh rate, scale factor | two displays, 1920×1080 each; the app's display at 240 Hz (`refresh_hz` 240.0); scale 100 % |
| Date, git commit | 2026-12-15, `5901090` (clean) |
| Script summary file | `xplat-2026-12-15-161600.json` |

Toolchain: Rust 1.100.0 (MSVC, from `rust-toolchain.toml`), Visual Studio Build Tools 2022
(Desktop development with C++), Git for Windows, Docker Desktop 29.1.3. Long paths are
turned on in Windows.

## Automated steps (from the summary file)

| Step | Result | Notes |
|---|---|---|
| prerequisites | ok | |
| libwebrtc | ok | new step: `run.ps1` now runs `scripts/libwebrtc.sh` in Git Bash |
| cargo test --workspace | pass | Docker running: server tests included |
| web lint / tests / type check | not run | not part of `run.ps1` |
| release build: GPUI | pass | `yapp-gpui.exe` 54.9 MB |
| release build: Tauri | not run | `run.ps1` builds GPUI only |
| fixture (SHA-256 matches `docs/benchmarks/fixtures.md`?) | ok | file SHA-256 `eec54224…7915ada2`; the data digest is checked by the `frozen_v1_digest` test, which passed |
| bench GPUI launch / scroll / switch | pass / pass / pass | numbers below |
| bench Tauri launch / scroll / switch | not run | `run.ps1` builds GPUI only |

`scripts/check.sh` (fmt, clippy `-D warnings`, `cargo deny`, every test) also passed on
this machine, in Git Bash.

### Numbers (medians over the runs; macOS from `../mac-m5pro/2026-12-13-gpui-*.json`)

| Metric | Windows (win-markus) | macOS (mac-m5pro) |
|---|---|---|
| Launch: first frame | 211.5 ms | 142.4 ms |
| Launch: interactive | 280.0 ms | 195.7 ms |
| Launch: memory (RSS) | 77.2 MB (working set; not comparable with macOS) | |
| Launch: idle CPU | 1.4 % of a core | not recorded |
| Scroll: frames in 20 s | 4,775 (240 Hz) | 2,401 (120 Hz) |
| Scroll: frame p50 / p95 / p99 | 4.2 / 4.6 / 4.8 ms | 8.3 / 8.4 / 8.4 ms |
| Scroll: frames over 16.7 / 33.4 ms | 3 / 2 | 0 / 0 |
| Switch: dispatch → painted p50 / p95 / p99 | 3.2 / 42.1 / 45.5 ms | 2.1 / 7.7 / 9.1 ms |
| Switch: painted over 16.7 / 33.4 ms (of 200) | 20 / 20 | 0 / 0 |

Windows launch times aren't comparable with macOS ones: on Windows the marks are measured
from the app's own `marks::init()`, not from process start, so they leave out loader and
pre-`main` time (`scripts/xplat/README.md`, Known limitations). Launches are warm only.

## Update: after #75 (2026-12-15, `1e7eb69`)

A third full run (`xplat-2026-12-15-174643*`, every step passes) on `main` with #75, plus
the before/after procedure from `docs/benchmarks/notes/switch-general.md`
(`gpui-switch-{before,after}.json`, `switch-probe-{before,after}.txt`; "before" is
`f7c2d88`, "after" is `main` at `b77f5d1`, on copies of one fixture).

| Switch, painted, median of 5 runs | first runs | this run |
|---|---|---|
| p50 / p95 / p99 | 3.2 / 42.1 / 45.5 ms | 2.6 / 11.1 / 13.1 ms |
| over 16.7 / 33.4 ms (of 200) | 20 / 20 | 1 / 0 |

| Into `general` | before | after |
|---|---|---|
| switch, painted p50 / p95 / max | 42.1 / 48.0 / 56.4 ms | 10.1 / 12.1 / 14.1 ms |
| probe: refresh kept view | 41.2 ms | 4.8 ms |
| probe: new `ListState` | 1.5 ms | 1.4 ms |
| the other nine channels, painted p50 | 2.7–3.7 ms | 2.0–2.8 ms |

The slow switches were all into `general`, and almost all of their time was the refresh's
count, as the notes' hypothesis said: 41 ms here against 9.7 ms on the Mac. With the
index it is 4.8 ms (Mac 1.8 ms). In the before/after run every switch into `general` fit
in one 60 Hz frame (max 14.1 ms); the full run had one at 17.1 ms.
It is still about four times the other channels: the count over the index, which the
notes put at about 2 ms per 100,000 rows on the Mac (here about 5 ms), plus a
100,000-entry `ListState` (1.4 ms).

The full run's log has one stray `System.Management.Automation.RemoteException` line after
the switch table: an empty stderr line, printed by the script as it was at `1e7eb69`. The
next commit fixes that; the log is kept as recorded.

## Manual checks

Not done yet. They need a person at the machine (the IME and Narrator checks) or a
settings change (150 %).

| Check | How | GPUI | Tauri | Notes |
|---|---|---|---|---|
| IME: Japanese | OS Japanese IME; type 「にほんご」 in the composer, convert, commit with Enter. Enter during composition must not send | not run | not run | |
| IME: Chinese | OS Pinyin IME; type and pick a candidate | not run | not run | |
| Screen reader | Narrator. Move through rail, channels, messages, composer; are names and roles announced? Is a new message announced? | not run | not run | ADR-0008's condition for GPUI |
| Keyboard only | Tab through everything; Ctrl-K search; Alt-Up/Down channels; Esc closes overlays | not run | not run | |
| Selection and copy | Ctrl-C on the selected message (GPUI); paste elsewhere | not run | not run | |
| Bidi and emoji | Scroll to RTL, CJK, ZWJ-emoji messages; are they shaped and ordered correctly? | not run | not run | |
| Markup safety | Fixture bodies with `<script>` and `<img onerror>` show as text | not run | not run | |
| HiDPI 150 % | Set OS scaling to 150 %; is text crisp and the layout correct? | not run | not run | |
| X11 vs Wayland (Linux) | | not applicable | not applicable | |
| Light / dark | Switch OS appearance while the app runs | not run | not run | |
| Reduced motion | Turn on the OS reduce-motion setting | not run | not run | |
| Notifications spike | | not built | not built | |
| Global shortcut spike | | not built | not built | |

## Observations

- **Every switch into one channel seems to take about 40 ms on Windows.** Of 200 switches,
  20 take over 33 ms in every run, while the rest take about 3 ms; on the Mac none goes
  over 10 ms. The benchmark cycles through 10 channels, so each is visited 20 times. A
  likely candidate is `general` (100,000 messages; the other nine have 2,000), but the
  benchmark records no per-channel times, so this is not confirmed.
- **The first run (`xplat-2026-12-15-153016*`) was disturbed and is kept for the record.**
  Its switch benchmark stalled (`--bench-switch did not finish within 120 s`, run 1), and
  its scroll benchmark got only 1,070 frames in 20 s (p95 33.7 ms) where the clean run got
  4,775 (p95 4.6 ms). Afterwards the switch benchmark passed 27 times out of 27 (25 runs
  through `yapp-bench`, one by hand, one with the window minimized), and the clean re-run
  passed everything. The cause was not found; something on the desktop at the time is
  the likeliest. `yapp-bench` discards the app's stderr, so a stalled run leaves no
  trace.
- **Setup on a fresh Windows machine:**
  - Git for Windows has neither `unzip` nor `7z`, so `scripts/libwebrtc.sh` couldn't
    unpack libwebrtc. Fixed in this pull request: it falls back to Windows' own `tar.exe`.
  - An existing Visual Studio Build Tools 2019 install was incomplete (`isComplete:
    false`). `run.ps1` rightly didn't accept it; Build Tools 2022 fixed that.
  - With this checkout's long path, libwebrtc's deepest file is 274 characters long, so it
    works only because long paths are turned on. `run.ps1` now warns when they're off.
- Nothing crashed. The first build (tests and release) took about 14 minutes.
