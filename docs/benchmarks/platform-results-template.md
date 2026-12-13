# Platform results: <machine id>

Copy this file to `docs/benchmarks/raw/<machine>/results.md` and fill it in after running
`scripts/xplat/run.sh` or `run.ps1`. Write "not run" rather than leaving a cell empty;
never write "pass" for something you did not try.

## Machine

| Field | Value |
|---|---|
| Machine id | |
| Hardware (CPU, RAM, GPU) | |
| OS and version / build | |
| Linux: distro, kernel, X11 or Wayland, GPU driver | |
| Display: resolution, refresh rate, scale factor | |
| Date, git commit | |
| Script summary file | `xplat-<stamp>.json` |

## Automated steps (from the summary file)

| Step | Result | Notes |
|---|---|---|
| prerequisites | | |
| cargo test --workspace | | server tests skipped? |
| web lint / tests / type check | | |
| release build: GPUI | | |
| release build: Tauri | | |
| fixture (SHA-256 matches `docs/benchmarks/fixtures.md`?) | | |
| bench GPUI launch / scroll / switch | | |
| bench Tauri launch / scroll / switch | | |

## Manual checks

Do each in both apps (`yapp-gpui` and `yapp-tauri`) with the fixture
(`YAPP_FIXTURE=benchmarks/out/fixture-v1.sqlite3`).

| Check | How | GPUI | Tauri | Notes |
|---|---|---|---|---|
| IME: Japanese | OS Japanese IME; type 「にほんご」 in the composer, convert, commit with Enter. Enter during composition must not send | | | |
| IME: Chinese | OS Pinyin IME; type and pick a candidate | | | |
| Screen reader | Windows: Narrator; Linux: Orca; macOS: VoiceOver. Move through rail, channels, messages, composer; are names and roles announced? Is a new message announced? | | | |
| Keyboard only | Tab through everything; Cmd/Ctrl-K search; Alt-Up/Down channels; Esc closes overlays | | | |
| Selection and copy | Select message text (Tauri) / Cmd/Ctrl-C on the selected message (GPUI); paste elsewhere | | | |
| Bidi and emoji | Scroll to RTL, CJK, ZWJ-emoji messages; are they shaped and ordered correctly? | | | |
| Markup safety | Fixture bodies with `<script>` and `<img onerror>` show as text | | | |
| HiDPI 150 % | Set OS scaling to 150 %; is text crisp and the layout correct? | | | |
| X11 vs Wayland (Linux) | Run both apps under each session type; note differences | | | |
| Light / dark | Switch OS appearance while the app runs | | | |
| Reduced motion | Turn on the OS reduce-motion setting | | | |
| Notifications spike | Not built in M0: write "not built" | | | |
| Global shortcut spike | Not built in M0: write "not built" | | | |

## Observations

Anything surprising: crashes, rendering glitches, high CPU at idle, slow first launch.
