# GPUI prototype notes (M0 Task 12)

## Dependency spike (2026-12-13)

Question: which GPUI crates can YAPP depend on with verifiable provenance?

| Crate | Version | crates.io owners | Repository field | Verdict |
|---|---|---|---|---|
| `gpui` | 0.3.0 | `github:zed-industries:crates-io` team plus Zed maintainers | zed-industries/gpui | **Use** |
| `gpui_platform` | 0.3.0 | `github:zed-industries:crates-io` team plus a Zed maintainer | zed-industries/gpui | **Use** (needed to create the application) |
| `gpui-pre` | 0.3.16 | one individual account, not on the Zed team | claims zed-industries/zed | **Reject**: the repository field points at Zed, but nothing ties the published code to a Zed commit |
| `gpui-component` | 0.13.0 | the same individual account | longbridge/gpui-kit | **Reject**: pins `gpui-pre =0.3.16` (and its `-apple`, `-platform`, … companions) |

Decision: official `gpui` and `gpui_platform` only. The prototype carries its own minimal
text input and list. The text input follows the IME pattern of the `examples/input.rs`
example shipped in the `gpui` crate (Apache-2.0).

Licences: `cargo deny check` passes (advisories, bans, licences, sources) with the GPUI
tree of 354 crates under the ADR-0001 allowlist.

Spike result: a hello window built with `gpui` 0.3.0 opens on macOS (mac-m5pro), renders
mixed CJK, emoji ZWJ and Arabic text, prints `YAPP_MARK first_frame`, and quits on its
own (debug build, first frame about 1.0 s).

### Build caveat: Metal shaders

`gpui_platform_macos` compiles its Metal shaders at build time, which needs Xcode's Metal
Toolchain component. That component is not installed on the reference machine (`cannot
execute tool 'metal' due to missing Metal Toolchain`). Installing it
(`xcodebuild -downloadComponent MetalToolchain`) changes the system outside this
repository, so it is left to the founder.

Until then, `yapp-gpui` builds with GPUI's `runtime_shaders` feature: shaders compile at
startup. This adds to startup time, so GPUI startup numbers taken this way overstate a
shipped build. Every GPUI startup result records the shader mode. Build with
`--no-default-features` for precompiled shaders once the toolchain is present.

*Update 2026-12-13:* the founder approved installing the toolchain on mac-m5pro
(Metal Toolchain 27B47). `yapp-gpui` now builds there with `--no-default-features`, and
`scripts/bench-desktop-mac.sh` picks precompiled shaders whenever the toolchain is
installed, writing the mode into the environment file.

## Prototype (`apps/desktop-gpui`, binary `yapp-gpui`)

| File | What it does |
|---|---|
| `bridge.rs` | Picks the data source: `YAPP_FIXTURE` (offline fixture via `ClientHandle::open_offline`, used by every benchmark) or the session saved by `yapp-cli login` (same `YAPP_SERVER` / data-dir defaults as the CLI). client-core runs on a 2-worker tokio runtime; GPUI awaits its tasks, and the tokio broadcast receiver delivers events on GPUI's foreground executor. |
| `theme.rs` | `docs/design/tokens.json` via `include_str!` + serde. Light/dark follows the window appearance and updates live. |
| `shell.rs` | Rail, sidebar, header, message list, composer, inspector, search overlay, offline/expired/empty/error/loading states, keyboard map. |
| `message_list.rs` | GPUI `list` + `ListState` (bottom-aligned, follow-tail, lazily measured variable-height rows) over `TimelineView`; rows fetched in 128-row chunks. Groups by author within 5 min, with day separators in the local time zone. Older rows are spliced in at the top without moving the view. |
| `composer.rs`, `text_input.rs` | Single-line input with IME composition, adapted from gpui's `examples/input.rs` (Apache-2.0, attributed in the file). It validates with `MessageBody::parse` before clearing, so a rejected draft stays editable. |
| `search.rs` | ⌘K / Ctrl+K: channels by name plus `ClientHandle::search` (3+ characters), highlighting the match. Enter or click opens the channel and scrolls to the message (`ChannelView::position_of`, added for this). |
| `bench.rs` | `--bench-scroll`, `--bench-switch`, frame summaries and `YAPP_BENCH_OUT` JSON. |

Keyboard: ⌘K/Ctrl+K search; ⌥↑/⌥↓ (Alt) previous/next channel; ⌘1…9/Ctrl+1…9
workspace; ⌘I/Ctrl+I inspector; Esc closes search and returns focus to the composer;
⌘C/Ctrl+C copies the selected message when the list has focus; Tab moves between rail,
channels, search button and retry buttons, with a visible focus ring.

### Marks and benchmark definitions in this toolkit

- `process_start`, `first_frame` and `interactive` are measured from the OS-reported process
  start (`crates/marks`; macOS `proc_pidinfo`, Linux `/proc/self/stat`).
- GPUI runs next-frame callbacks at the start of a frame tick, before that tick draws. A
  `PaintProbe` element painted last in the root records when each frame's paint finished.
  `first_frame` and `interactive` are the paint-end time of the first frame painted after
  the state they describe. `present()` follows directly; GPU execution and scan-out are not
  observable from GPUI.
- `--bench-scroll`: each frame callback scrolls the `general` list up by 3000 px/s × the
  time since the previous callback, for 20 s. `frame_*` is the callback-to-callback
  interval, so a slow draw delays the next callback. The run also records `scrolled_px`,
  `rows_passed` and `refresh_hz`.
- `--bench-switch`: 200 switches round-robin over the first 10 non-empty channels.
  - `painted_*`: dispatch → end of the first paint showing the target channel.
  - `next_frame_*`: dispatch → the next frame callback. This is a conservative bound
    that includes waiting for the next vsync.
  - `switches`: every switch with its `from` and `to` channel names and both times, for
    per-channel results (schema 2). Each switch is logged to stderr as it starts.
  - The channel index is built on the UI thread on a channel's first visit (`open_channel`); revisits refresh the kept view (`views.rs`), as Tauri does. See "Workload parity" in `docs/benchmarks/README.md`.

### Known gaps (evidence for ADR-0008)

- **No text selection inside messages.** GPUI 0.3 has no selectable-text element; Zed builds
  its own. The prototype copies a whole message (click it, then ⌘C). Range selection would
  need a custom element like `text_input.rs`, roughly as much code again.
- **Single-line composer.** No multi-line editing (Shift+Enter) or paste of multi-line text
  as lines. The example input is single-line.
- **Load older** runs only when online (fixture caches are complete). It was not exercised
  against a server in this session.
- The inspector shows channel facts only: member lists are not in the M0 protocol.
- Bidirectional text: GPUI shapes with CoreText on macOS, but whether mixed RTL/LTR lines
  are ordered correctly is **unverified** (manual check below).
- Accessibility: GPUI 0.3 exposes AccessKit roles and labels (`.role()`, `.aria_label()`;
  they need an element id). The prototype labels the rail, channel list and items, message
  rows (author, time, first 280 characters), composer, search dialog and results, banner
  and buttons. **Whether VoiceOver actually reads them is unverified.**
- Reduced motion: the prototype has no animations, so there is nothing to reduce. GPUI also
  exposes `App::reduce_motion()` for later work.

## Verification status (2026-12-13, mac-m5pro)

Done in this session:

- 7 unit tests: theme tokens, grouping and day separators, list splice plan, snippet
  highlighting, percentile summary, bench flags. Plus a client-core test for
  `position_of`.
- Clippy clean.
- A release build (13.6 MB, runtime shaders) opens the 120k-message fixture and renders
  the ready shell (`general`, 100,000 rows) without errors.

**Blocked: the screen was locked during the autonomous session.** With the session locked
(`CGSSessionScreenIsLocked = Yes`), macOS stops delivering display-link ticks to the window.
Frames still paint on invalidation, but frame callbacks after that never run. As a result:

- `first_frame` was observed; `interactive` was not, because its frame callback never ran;
- `--bench-scroll` and `--bench-switch` cannot run;
- screenshots fail (`could not create image from display`).

None of these are product failures, but none are verified either. They need an unlocked
session. Smoke marks from the locked session (`process_start` 11–13 ms, `first_frame`
134–157 ms on warm launches; 278 ms pre-main on the first launch of a freshly built binary)
are **not results**: one machine, locked screen, no harness.

### Manual checklist (pending: founder, unlocked session)

- [ ] `YAPP_FIXTURE=benchmarks/out/fixture-v1.sqlite3 target/release/yapp-gpui` prints
  `YAPP_MARK interactive`.
- [ ] Japanese IME (macOS Kotoeri) in the composer: composition underline, candidate
  window position, commit with Enter (does not send while composing).
- [ ] Click a message, press ⌘C, paste elsewhere: the full body.
- [ ] VoiceOver reads the channel list, a message row and the composer.
- [ ] Fixture overlays render: emoji ZWJ families, flags, Arabic/Hebrew (and mixed) lines,
  CJK, combining marks. `<script>` and `<img onerror>` payloads appear as literal text.
- [ ] Light/dark switch follows System Settings live.
- [ ] Narrowing the window below 900 px hides the inspector; at 800 px the layout holds.
- [ ] ⌘K finds `general` by name and a CJK substring from a message; Enter jumps to it.
- [ ] Screenshots: `docs/benchmarks/screenshots/gpui-{light,dark,search,narrow}.png`.
