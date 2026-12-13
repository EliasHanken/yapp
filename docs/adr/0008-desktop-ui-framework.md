# ADR-0008: Desktop UI framework

- Status: **open** — decided at the end of M0 from measured evidence
- Date: 2026-12-13

## Context

The desktop UI must feel native and fast, and run on macOS, Windows and Linux. We must
not build a custom UI toolkit. The core stays Rust either way. The founder approved
building **the same timeboxed workload** in both leading candidates.

## Candidates

| Candidate | Version at start | Licence | Notes |
|---|---|---|---|
| **GPUI** (Zed) | `gpui` 0.3.0 on crates.io | Apache-2.0 | Native GPU rendering (Metal; Vulkan/DX on others). Pre-1.0 API. Component kit `gpui-component` 0.13 depends on `gpui-pre` =0.3.16, a republished fork. Its **provenance must be verified** before adoption, otherwise we use official `gpui` alone. |
| **Tauri 2 + React + TypeScript** | `tauri` 2.13.1, React 19.3, Vite 8, TS 7 | Apache-2.0 OR MIT | System webview (WKWebView, WebView2, WebKitGTK). Mature text, IME and a11y via the browser engine. Higher memory, from webview helper processes. Tauri 3 is alpha, so it is excluded. |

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

_To be written at the end of M0, with the filled table, raw-data links and a
recommendation._ If the native framework fails key usability gates, Tauri is acceptable
(per the brief).

## Consequences

The losing prototype is deleted after the decision, preserving its results and a git tag
`m0-ui-<candidate>`.
