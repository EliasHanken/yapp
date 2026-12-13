# Tauri + React prototype notes (M0 Task 13)

## Stack and provenance

- Scaffolded with the official `create-tauri-app` (`pnpm create tauri-app --template
  react-ts`), then reshaped. Template leftovers were removed: the greet command and the
  `opener` plugin.
- Tauri 2 (Rust crates `tauri`, `tauri-build`; npm `@tauri-apps/api`, `@tauri-apps/cli`),
  React 19, `@tanstack/react-virtual` 3, Vite 8, TypeScript 6.
- Layout: `apps/desktop-tauri/package.json` (+ `pnpm-lock.yaml`, `vite.config.ts`,
  `eslint.config.js`) with the page in `web/` and the Rust app in `src-tauri/` (a workspace
  member, so `cargo deny`, clippy and tests cover it).
- Both prototypes use the workspace release profile (thin LTO, 1 codegen unit), so
  binary sizes and speed compare like with like.

### Licences

- Rust: `cargo deny check` passes with the Tauri tree under the ADR-0001 allowlist.
- JavaScript shipped in the bundle (`pnpm licenses list --prod`, 2026-12-13):

| Package | Licence |
|---|---|
| @tanstack/react-virtual, @tanstack/virtual-core | MIT |
| @tauri-apps/api | Apache-2.0 OR MIT |
| react, react-dom, scheduler | MIT |

- All JavaScript, including build and lint tools (`pnpm licenses list`):
  - MIT 235, Apache-2.0 15, ISC 8, BSD-2-Clause 6, Apache-2.0 OR MIT 3, BSD-3-Clause 2,
    MPL-2.0 2 (`lightningcss`);
  - **BlueOak-1.0.0 2** (`minimatch`, `@isaacs/nonrecursive-glob-match`) and
    **Python-2.0 1** (`argparse`). These two licences are not on the ADR-0001 allowlist.
    Both are OSI-approved permissive licences, used only by ESLint at development time,
    and not distributed in the app. The founder amended ADR-0001 on 2026-12-13 to allow
    them for development-only tooling.

## Security posture

- CSP: `default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:`, plus
  `freezePrototype`. No remote URLs. `withGlobalTauri` is off.
- IPC: `capabilities/default.json` grants the app's own commands and event listening,
  nothing else (no filesystem, shell, opener, HTTP or window-control plugins).
  `build.rs` declares each command so it gets an `allow-<command>` permission.
- Every command argument is treated as untrusted input:
  - channel ids are parsed as UUIDs;
  - row ranges are capped at 512 rows per call;
  - bodies go through `MessageBody::parse` in client-core;
  - `mark` accepts only `first_frame` and `interactive`;
  - `bench_report` keeps only finite numbers under `[A-Za-z0-9_]{1,64}` keys and cannot
    override the identity fields (unit-tested).
- Message bodies render as React text (escaped). ESLint `react/no-danger` is an error;
  checked by linting a probe file with `dangerouslySetInnerHTML`, which failed lint as
  intended.
- The session token stays in Rust (client-core). Nothing token-related crosses IPC.

## Prototype

| File | What it does |
|---|---|
| `src-tauri/src/main.rs` | Same data-source contract as `yapp-gpui` (`YAPP_FIXTURE`, or the session saved by `yapp-cli login`); opens the client on Tauri's tokio runtime; forwards `ClientEvent` as `client-event`. |
| `src-tauri/src/commands.rs` | `app_state`, `workspaces`, `channel_open`, `channel_rows`, `position_of`, `send_message`, `retry`, `load_older`, `search`, `bench_report`, `mark`. `ChannelView`s live in Rust; the page asks for row windows. |
| `web/src/theme.ts` | Imports `docs/design/tokens.json` and sets CSS variables; follows `prefers-color-scheme` and `prefers-reduced-motion` live. |
| `web/src/MessageList.tsx`, `rowCache.ts` | `@tanstack/react-virtual` with dynamic measurement over 128-row IPC windows. Opens at the bottom (`initialOffset`), follows the tail, groups and adds day separators (`layout.ts`). Native text selection. |
| `web/src/Composer.tsx` | Textarea: Enter sends, Shift+Enter adds a newline, Enter during IME composition commits instead of sending. Errors keep the draft. |
| `web/src/Search.tsx` | ⌘K/Ctrl+K dialog: channels by name plus `search` (3+ characters), stale results discarded, arrow keys, Enter, Esc. A hit opens the channel and scrolls to the message. |
| `web/src/App.tsx` | Shell, states (loading, signed out, error, offline/expired banners, empty channel), keyboard map, inspector, bench drivers. |

### Accessibility

- Rail and channels are `nav` / `ul` with buttons and `aria-current`.
- Messages are `role="list"` with `listitem`s carrying `aria-setsize`/`aria-posinset` (the
  list is virtualized) and an author/time label.
- The composer is a labelled textarea; search is a `dialog` with a `listbox`.
- New messages from others are announced through a separate visually hidden
  `role="log" aria-live="polite"` region. **Ruling:** the brief asked for `log` on the list
  itself, but on a virtualized list that would announce every row scrolled into the DOM.
- Focus rings use `:focus-visible` with the token colour.
- **VoiceOver behaviour is unverified** (manual check below).

### Marks and benchmark definitions in this toolkit

- `process_start` is printed by Rust at the top of `main`, from the OS process start
  (`crates/marks`).
- `first_frame` and `interactive`: the page measures "after paint" as a message posted
  from inside `requestAnimationFrame` (rAF runs before paint, the message after it). It
  calls `mark(name, ago_ms)`, and Rust stamps OS-start time minus `ago_ms`, so the IPC hop
  is not counted.
  - `first_frame` is the first painted frame of page content. The native window may show a
    blank frame earlier.
  - `interactive` is the first paint after `general`'s newest rows are committed and the
    composer has focus.
- `--bench-scroll`: an rAF loop scrolls the list up by 3000 px/s × elapsed time for 20 s.
  `frame_*` is the rAF-to-rAF interval (the same definition as GPUI's callback interval).
  The run also records `scrolled_px` and `rows_passed`. The refresh rate is not exposed to
  the page.
- `--bench-switch`: 200 switches over the first 10 non-empty channels. Each switch is
  `channel_open` + fetching the newest 128 rows over IPC + a synchronous React commit
  (`flushSync`).
  - `painted_*`: dispatch → after paint.
  - `next_frame_*`: dispatch → the following rAF.
  - The same definitions as GPUI; this toolkit pays IPC and JSON costs that GPUI doesn't.
  - `channel_open` builds a channel's index on its first visit and refreshes the kept view
    afterwards, as GPUI does. Commands are synchronous, so they run on the main thread.
- `--bench-scroll` also reports `blank_frames`: frames in which a visible row was still a
  placeholder (rows arrive asynchronously). See "Workload parity" in
  `docs/benchmarks/README.md`.

### Known gaps

- Load older runs only when online; it was not exercised against a server here.
- Prepending older rows re-anchors by index (`scrollToIndex`), not pixel-exact.
- No per-message copy shortcut; native selection plus ⌘C covers it.
- Member lists are not in the M0 protocol.

## Verification status (2026-12-13, mac-m5pro)

Done in this session:

- Vitest 3/3: grouping and day separators, snippet parsing, percentile parity with the
  Rust tools.
- `cargo test -p yapp-tauri` 2/2: bench report filtering, flags.
- `tsc` and ESLint clean. Clippy clean. `cargo deny` passes.
- `pnpm tauri build`: **`.app` 10.46 MiB, `.dmg` 4.08 MiB** (aarch64, release). Startup
  and memory are not measured yet.
- A probe build, since reverted, confirmed in the locked session that the page script
  runs, IPC passes the CSP and capability allowlist, `app_state` reaches `ready` with the
  fixture, and `workspaces` returns both fixture workspaces.

**Blocked, as for GPUI: the screen was locked.** WKWebView does not run
`requestAnimationFrame` for a window on a locked screen. So `first_frame`, `interactive`,
both benches and screenshots could not run. Pending an unlocked session; not faked.

### Manual checklist (pending: founder, unlocked session)

- [ ] `YAPP_FIXTURE=$PWD/benchmarks/out/fixture-v1.sqlite3 "target/release/bundle/macos/YAPP Tauri prototype.app/Contents/MacOS/yapp-tauri"`
  prints `first_frame` and `interactive`.
- [ ] Japanese IME (Kotoeri): composition, candidate window, Enter commits without sending.
- [ ] Drag-select part of a message and copy it.
- [ ] VoiceOver reads the channel list, a message and the composer, and announces an
  incoming message once.
- [ ] Fixture overlays: emoji ZWJ, flags, RTL/mixed, CJK, combining marks;
  `<script>`/`<img onerror>` bodies shown as text.
- [ ] Light/dark and reduced motion follow System Settings live.
- [ ] Below 900 px the inspector hides; at 800 px the layout holds.
- [ ] ⌘K: `general` by name, a CJK substring, Enter jumps to the message.
- [ ] Screenshots: `docs/benchmarks/screenshots/tauri-{light,dark,search,narrow}.png`.
