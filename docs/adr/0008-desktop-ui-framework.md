# ADR-0008: Desktop UI framework

- Status: **accepted — GPUI** (founder decision, 2026-12-13)
- Date: 2026-12-13

## Decision (2026-12-13)

**GPUI.** The founder chose it after the macOS measurements, ending the bake-off: deciding
now is worth more than finishing the evaluation matrix. On macOS GPUI used half Tauri's
memory (122 vs 233 MiB), ~0 % vs 2.8 % idle CPU, rendered scrolling at 120 Hz with p95 8.4 ms
(Tauri 25 ms at 60 Hz) and switched channels in 7.7 vs 23 ms p95; it led 54.2 to 49.0 on the
68 points scored. The founder's hands-on check on macOS: ⌘K search, emoji and mixed
scripts, and light/dark switching work, and the app "feels super quick and instant".

Known gaps carried into M1, first in line before other UI work:

- **Composer is single-line:** long text runs out of the box instead of wrapping, and
  pasted line breaks become spaces (founder report). M1 builds a wrapping multi-line
  composer (Shift+Enter for a new line).
- **Message text selection:** only whole-message copy exists; partial selection needs a
  selectable-text element.
- **Unverified, accepted as risk:** IME composition (Japanese/Chinese) and screen-reader
  access were not checked by hand. The founder skipped them; GPUI's input handler is the
  path Zed uses for IME, so they are expected to work. Windows and Linux builds are not run.

The Tauri prototype is removed from the tree; its code stays at tag `m0` (the end of M0). The
rest of this record is the evaluation as it stood when the decision was made.

## Context

The desktop UI must feel native and fast, and run on macOS, Windows and Linux. We must
not build a custom UI toolkit. The core stays Rust either way. The founder approved
building **the same timeboxed workload** in both leading candidates.

## Candidates

| Candidate | Version at start | Licence | Notes |
|---|---|---|---|
| **GPUI** (Zed) | `gpui` 0.3.0 on crates.io | Apache-2.0 | Native GPU rendering (Metal; Vulkan/DX on others). Pre-1.0 API. Component kit `gpui-component` 0.13 depends on `gpui-pre` =0.3.16, a republished fork. Its **provenance must be verified** before adoption, otherwise we use official `gpui` alone. |
| **Tauri 2 + React + TypeScript** | `tauri` 2.13.1, React 19.3, Vite 8, TS 6 | Apache-2.0 OR MIT | System webview (WKWebView, WebView2, WebKitGTK). Mature text, IME and a11y via the browser engine. Higher memory, from webview helper processes. Tauri 3 is alpha, so it is excluded. |

No third toolkit is evaluated unless both fail the must-pass gates.

## Workload (identical in both)

Workspace rail, channel sidebar, virtualized message list over the 100k-message fixture,
composer with visible delivery state, ⌘K/Ctrl+K search overlay (channels plus FTS over
cached messages), keyboard navigation, and light/dark/system theme from
`docs/design/tokens.json`. Both apps drive the same `client-core` against the same server
and the same fixture database.

## Evaluation

**Must-pass gates.** Failing any one disqualifies a candidate unless there's a credible
fix path:

1. Builds and runs the workload on macOS arm64, Windows x64 and Linux x64 (Linux: report
   X11 and Wayland separately).
2. IME composition works in the composer (Japanese and Chinese input on macOS and Windows).
3. Message text can be selected and copied.
4. VoiceOver/Narrator/Orca can reach and read the composer, channel list and message
   items.

**Scored criteria** (weights sum to 100). Each is scored 1–5, with the measurement or
observation linked:

| Criterion | Weight | Evidence |
|---|---|---|
| Idle process-tree memory | 15 | benchmarks/README.md method |
| Cold/warm launch to interactive | 10 | ″ |
| Scroll frame time p95/p99 | 10 | `--bench-scroll` |
| Channel switch p95 | 5 | `--bench-switch` |
| Idle CPU | 5 | ″ |
| Accessibility depth (beyond gate) | 10 | manual checklist |
| IME/Unicode/RTL/emoji rendering fidelity | 10 | fixture visual check |
| Rich editing outlook (mentions, formatting, paste) | 8 | prototype + ecosystem review |
| Packaging and signing (size, notarization, MSI/AppImage/deb) | 7 | smoke packages |
| Clipboard, notifications, global shortcut (push-to-talk) | 7 | spike per platform |
| Screen-capture integration outlook (M2b) | 5 | API review |
| Developer velocity and API stability | 8 | timebox outcome: % of workload done |

## Decision

**Status at the end of M0: still open. The evidence needed to decide does not exist yet,
and this ADR does not pretend otherwise.** Both prototypes build on macOS and implement the
workload. Only startup to the ready shell over the fixture has been verified (GPUI
rendered it; a Tauri probe build reached `ready`). The interactive workload has not
been exercised in either app. The overnight session ran with the screen locked, so macOS delivered no
display-link ticks or `requestAnimationFrame` callbacks. That means no launch, memory,
scroll, switch or idle measurement, no screenshot and no manual gate check could run
(see `docs/benchmarks/notes/{gpui,tauri}.md`). Windows and Linux have not been run yet.

### Gates (evidence so far)

| Gate | GPUI | Tauri + React |
|---|---|---|
| 1. Builds and runs on macOS / Windows / Linux | macOS: builds (release, runtime shaders) and renders the ready shell over the 120k fixture. Windows, Linux: **not yet run** | macOS: `pnpm tauri build` produced `.app` and `.dmg`; IPC, CSP and the fixture verified by a probe build. Windows, Linux: **not yet run** |
| 2. IME composition (Japanese, Chinese) | Implemented on GPUI's input-handler/marked-text path (from `gpui` `examples/input.rs`). **Unverified** | Native `<textarea>`; Enter is ignored while `isComposing`. **Unverified** |
| 3. Select and copy message text | **Partial:** a whole message can be copied (select it, then ⌘C). GPUI 0.3 has no selectable-text element. Fix path: a custom element like `text_input.rs`, roughly as much code again | Native browser selection plus ⌘C, by construction. **Unverified by hand** |
| 4. Screen reader reaches composer, channels, messages | AccessKit roles and labels on every listed element. **Unverified** with VoiceOver | ARIA roles, `aria-setsize`/`posinset`, a live region for new messages. **Unverified** |

No candidate is disqualified. GPUI's gate 3 is a known shortfall with a credible fix path.

### Scored criteria (evidence so far)

Only criteria backed by an artefact are scored. "—" means no evidence yet. Performance
rows use one rubric against the proposed targets in `docs/benchmarks/README.md`: 5 meets
the stretch target (or, with no stretch, meets the target by at least 2×), 4 meets the
target or ceiling, 3 misses it by up to 1.5×, 2 by 1.5–3×, 1 by more. Performance scores
are macOS-only until the Windows and Linux runs exist, and may be revised then.

| Criterion | Weight | GPUI | Tauri | Evidence |
|---|---|---|---|---|
| Idle process-tree memory | 15 | 4 | 2 | macOS: 122 MiB (1 process) vs 233 MiB (4 processes) `phys_footprint` median; ceiling 150 MB. [m0-desktop.md](../benchmarks/m0-desktop.md) |
| Cold/warm launch to interactive | 10 | 5 | 5 | macOS warm median: 196 ms vs 361 ms; both under the 500 ms stretch. Cold not measured: provisional |
| Scroll frame time p95/p99 | 10 | 5 | 3 | macOS: 8.35 / 8.36 ms at 120 Hz vs 25 / 27 ms at WebKit's 60 Hz cap; target p95 ≤ 16.7 ms |
| Channel switch p95 | 5 | 5 | 5 | macOS painted p95: 7.7 ms vs 23 ms; both more than 2× under the 50 ms target |
| Idle CPU | 5 | 5 | 2 | macOS median: 0.003 % vs 2.8 %; target < 1 %. Tauri cause unconfirmed (see m0-desktop.md note 2) |
| Accessibility depth | 10 | — | — | Pending the manual checklist |
| IME/Unicode/RTL/emoji fidelity | 10 | — | — | Pending the fixture visual check |
| Rich editing outlook | 8 | 2 | 5 | GPUI: single-line composer; no published editor component with verifiable provenance (`gpui-component` was rejected on provenance); multi-line, mentions and formatting would be built in-house. Tauri: the browser's editing, spellcheck and paste, and mature editor libraries |
| Packaging and signing | 7 | 3 | 4 | Measured on macOS (`docs/benchmarks/m0-desktop.md`): GPUI 13.6 MB executable, 6.2 MB hand-made dmg, no bundler; Tauri `.app` 10.5 MiB and `.dmg` 4.1 MiB from one command. Signing, notarization, MSI and AppImage were not tried for either |
| Clipboard, notifications, global shortcut | 7 | — | — | Spike not run (Task 16 template lists it) |
| Screen-capture outlook (M2b) | 5 | — | — | API review not done |
| Developer velocity and API stability | 8 | 3 | 4 | Both completed the workload inside the timebox. GPUI: 3,286 lines of Rust, including a hand-built text input and chunked list, leaving two usability gaps (above); pre-1.0 API. Tauri: 602 lines of Rust plus 1,088 of TypeScript and CSS; one gap (prepend re-anchors by index) |
| **Scored so far** | **68 of 100** | **54.2 of 68** | **49.0 of 68** | Weighted: score ÷ 5 × weight. 32 points are still unscored, so either candidate can still win |

### Decision rule, fixed before the numbers exist

To keep the result from being argued after the fact, the founder's measurement runs
decide as follows:

1. Run `scripts/bench-desktop-mac.sh` (unlocked screen, on power) and the macOS manual
   checklists, then `scripts/xplat/` on Windows and Linux with the results template.
2. A candidate is out if it fails a gate on any platform with no credible fix path.
3. Fill the remaining rows (1–5 per criterion, linked to raw files) and compute the
   weighted total.
4. **GPUI is chosen only if** it passes gates 2 and 4 on macOS and Windows **and** its
   weighted total is within 10 points of Tauri's, or ahead. In that case M1 budgets
   selectable message text and a multi-line composer before any other UI work.
   Otherwise **Tauri is chosen**, which the brief allows when the native option fails
   key usability gates.

**Where it stands after the macOS measurements (2026-12-13): GPUI leads 54.2 to 49.0 on
the 68 points scored.** GPUI's performance advantage is real and large on macOS: half the
memory, roughly zero idle CPU, 120 Hz scrolling and 3× faster switches. Under rule 4,
GPUI therefore wins **if** it passes gates 2 (IME) and 4 (screen reader) on macOS and
Windows. Those manual checks, plus the 32 unscored points (accessibility depth and
IME/Unicode fidelity, where Tauri is expected to be stronger; clipboard, notifications
and shortcuts; screen-capture outlook), now decide it. The earlier lean towards Tauri is
withdrawn; there is no lean until the gate checks are done.

## Consequences

When the founder signs off the decision, the losing prototype is deleted at the start
of M1. Its results stay in `docs/benchmarks/`, and its code stays reachable through a git
tag `m0-ui-<candidate>`, created before removal. Until then, both prototypes stay in the
tree and in `scripts/check.sh`.
