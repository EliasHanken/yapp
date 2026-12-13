# M0 desktop comparison: GPUI vs Tauri + React (mac-m5pro)

**Status: only package sizes are measured.** The autonomous session ran while the screen
was locked. With the screen locked, macOS stops frame callbacks (GPUI's display-link ticks)
and WKWebView pauses `requestAnimationFrame`, so no launch, memory, CPU, scroll or switch
number from that session would be valid. None are reported. To produce them in one go:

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

## Metrics not yet measured

| Metric | Target (stretch / ceiling) | GPUI | Tauri |
|---|---|---|---|
| Cold launch → interactive | ≤ 500 ms / ≤ 1 s | not measured | not measured |
| Warm launch → interactive (median of runs 2–11) | ≤ 500 ms / ≤ 1 s | not measured | not measured |
| Idle process-tree memory (RSS; `phys_footprint`) | ≤ 80 MB / ≤ 150 MB | not measured | not measured |
| Idle CPU over 60 s | < 1 % of one core | not measured | not measured |
| Scroll frame interval p95 (60 Hz basis) | ≤ 16.7 ms | not measured | not measured |
| Channel switch p95 (`painted_*`) | ≤ 50 ms | not measured | not measured |

Definitions of each toolkit's marks and bench timings are in `notes/gpui.md` and
`notes/tauri.md`. They were made to match: the paint-end of the first frame after the
state change, plus a conservative next-frame bound. The Tauri switch also pays IPC and
JSON costs that GPUI doesn't.
