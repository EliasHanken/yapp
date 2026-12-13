# M0 desktop comparison: GPUI vs Tauri + React (mac-m5pro)

**Status: macOS warm launch, memory, idle CPU, scroll and switch measured 2026-12-13**
(section below). Cold launch, Windows and Linux are not measured yet. The overnight
session could not measure anything but size because the screen was locked: macOS then
stops frame callbacks (GPUI's display-link ticks) and WKWebView pauses
`requestAnimationFrame`. To reproduce:

```sh
scripts/bench-desktop-mac.sh          # warm launch ×11, scroll ×5, switch ×5, both apps
COLD=1 scripts/bench-desktop-mac.sh   # also cold launches after `sudo purge` (asks for sudo)
```

The script refuses to run on a locked screen, on battery, or with Safari open. It records
an environment file (commit, fixture SHA-256, `rustc -Vv`, macOS version, display refresh,
machine JSON, sizes) next to the raw reports in `raw/mac-m5pro/`.

## Package size (measured 2026-12-13)

These are the builds from the Task 13/14 session. Later rebuilds differ slightly; for
example, the xplat run log shows a 13,749,648 B GPUI executable from a later commit.

| | GPUI (`yapp-gpui`) | Tauri (`yapp-tauri`) |
|---|---|---|
| Executable | 13,562,464 B (12.9 MiB) | 10,863,984 B (10.4 MiB) |
| App bundle (`.app`) | not bundled (no GPUI bundler in M0) | 10,716 KiB on disk (`du -sk`; tauri reports 10.46 MiB) |
| Compressed (UDZO `.dmg`) | 6,241,005 B (5.95 MiB) for the bare executable | 4,281,455 B (4.08 MiB) |

Notes:

- Both apps use the same workspace release profile: thin LTO, 1 codegen unit, line-table
  debug info, `strip = "debuginfo"`. aarch64, release.
- The GPUI DMG was made by hand with `hdiutil create -format UDZO` over a folder holding
  only the executable. Tauri's comes from `tauri build`. A GPUI `.app` would add an
  `Info.plist` and icons (tens of KB).
- The GPUI build compiles its Metal shaders at runtime (`runtime-shaders`, see
  `notes/gpui.md`). Precompiled shaders add a `.metallib` to the binary.
- **Tauri's size excludes the system WebView (WebKit), which macOS provides; GPUI ships
  its own renderer.** On Windows, WebView2 is also a system component. On Linux,
  WebKitGTK is a distribution dependency.
- Against the proposed target (≤ 25 MB, `README.md`), both are under. This is one build
  on one machine, not a trend.

## macOS results (measured 2026-12-13)

One run of `scripts/bench-desktop-mac.sh` at commit `6f7d006`, on mac-m5pro (Apple M5 Pro,
24 GiB, macOS 27.0.1, built-in 3024×1964 Retina display at 120 Hz), on power, Safari
closed. GPUI used **precompiled** Metal shaders. Release builds. Raw reports and the
environment file: `raw/mac-m5pro/2026-12-13-{gpui,tauri}-{launch,scroll,switch}.json`,
`raw/mac-m5pro/2026-12-13-environment.txt`. Launch: 11 runs, run 1 excluded as warm-up,
median of the other 10. Scroll and switch: 5 runs each, median of the per-run values.

| Metric | Target (stretch / ceiling) | GPUI | Tauri |
|---|---|---|---|
| Warm launch → interactive, median (p95) | ≤ 500 ms / ≤ 1 s | **196 ms** (263) | **361 ms** (see note 1) |
| Warm launch → first frame, median | — | 142 ms | 361 ms |
| Idle process-tree memory, `phys_footprint` median | ≤ 80 MB / ≤ 150 MB | **122 MiB**, 1 process | **233 MiB**, 4 processes |
| Idle process-tree RSS, median | (same) | 131 MiB | 201 MiB |
| Idle CPU, median | < 1 % of one core | **0.003 %** | **2.8 %** (see note 2) |
| Scroll frame interval p50 / p95 / p99 | p95 ≤ 16.7 ms (60 Hz basis) | 8.33 / **8.35** / 8.36 ms at 120 Hz | 17 / **25** / 27 ms at 60 Hz (see note 3) |
| Scroll frames over 33.4 ms; blank frames | — | 0; n/a | 0; 0 |
| Channel switch, painted p95 (next frame p95) | ≤ 50 ms | **7.7 ms** (8.4) | **23 ms** (36) |
| Cold launch | ≤ 500 ms / ≤ 1 s | not measured | not measured |

Against the proposed targets: GPUI meets the memory ceiling (not the stretch), idle CPU,
scroll and switch targets. Tauri meets the launch and switch targets, and misses the memory
ceiling (233 MiB vs 150 MB), idle CPU (2.8 % vs 1 %) and scroll p95 (25 ms vs 16.7).

Notes:

1. Tauri launch run 4 took 50.7 s to its first frame, with half the usual memory and
   almost no CPU; run 5 also had low memory and CPU. That pattern matches a window that
   was not visible (occluded or display dimmed). It is kept in the raw file and moves the
   Tauri p95 to 50.7 s; the median of 10 is unaffected (361 ms; 348 ms without runs 4–5).
   Rerun before treating the Tauri p95 as meaningful.
2. The Tauri prototype has no timers or animations at idle (checked: no `setInterval`, no
   running `requestAnimationFrame`, one CSS hover transition). The two hidden-window runs
   idled at 0.01 %, so the cost is tied to rendering a visible window; the focused
   composer's blinking caret repainting through WebKit's processes is the leading
   suspect, unconfirmed. A fix path may exist; until shown, the number stands.
3. WKWebView delivers `requestAnimationFrame` at 60 Hz on this 120 Hz display, and its
   timestamps have 1 ms resolution, so the "over 16.7 ms" count (≈ 620 of 1,200) is mostly
   17 ms frames from rounding. The p95 of 25 ms means some frames slipped a vsync. GPUI
   renders at the display's 120 Hz.
4. One run each, one machine. RSS is not comparable across operating systems.

Definitions of each toolkit's marks and bench timings are in `notes/gpui.md` and
`notes/tauri.md`. They were made to match: the paint-end of the first frame after the
state change, plus a conservative next-frame bound. The Tauri switch also pays IPC and
JSON costs that GPUI doesn't.
