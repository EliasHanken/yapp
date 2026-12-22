# Terminal sharing spike (slice 0)

- Status: done 2026-12-22, on the reference Mac (Apple M5 Pro, macOS 27.0.1, Rust 1.100.0).
  Other builds were running (load average 8 to 11), so read times and CPU as approximate.
- Related: [the plan](../plans/2026-12-22-terminal-sharing.md), [the LiveKit spike](livekit-spike.md).
- Code: `spikes/terminal/` on the branch `spike/terminal-sharing`, throwaway, its own Cargo
  workspace.
  `run-drive.sh` runs the shell tests and `run-measure.sh` the measurements, both with an
  empty environment and a temporary HOME. The rights test is `terminal-spike-call rights`.

## Verdict

**Go, for macOS and Linux as planned, with the changes in section 6.** LiveKit gives and takes
the data right during a call within milliseconds. The helper is 0.69 MB and costs next to
nothing in normal use. In zsh a suggestion arrives only after Ctrl+Y and never ran by itself.

Not settled here: bash 4+, fish, PowerShell, Linux and Windows (section 5).

## 1. The data right, on `livekit/livekit-server:v1.14.0`

Three people joined with passes like the ones our server mints (`canPublishData: false`).

| Question | Result |
|---|---|
| Sending without the right | Nobody received anything. The SDK reports no error |
| Giving it during a call (`UpdateParticipant`) | First packet at the viewer 4.8 ms after asking (median of 20), 9.4 ms at most |
| Taking it back | Last packet 1.4 ms after asking (median of 20), 7.6 ms at most. Nothing after, 20 of 20 |
| Their microphone track meanwhile | Still published after 40 changes. Sound itself wasn't measured |
| Packets addressed to one person | That person got 55 of them, the third person 0 |
| Who the packets came from | The sharer's identity on every packet. That LiveKit overwrites a false one was read in `participant.go` (1.14.0), not tried |
| Someone never given the right | Nobody received anything |
| Rejoining with a fresh pass of ours | The right is gone |

Two things to know:

- **`UpdateParticipant` replaces everything.** Sending only `canPublishData: true` turned off
  that person's publishing and subscribing. Leaving out the sources emptied that list.
- **An old token brings the right back.** LiveKit sends each client a new 10-minute token
  after every change. One saved while sharing was allowed, used to rejoin after it was taken
  back, had the data right again: 57 packets arrived. An ordinary app won't do this; a changed
  one can. `UpdateParticipant` has nothing in our use of it that voids tokens.

## 2. Suggestions and Ctrl+Y

117 checks, all passing, in zsh (plain, login, vi keys) and against bash 3.2, sh, vim (normal
and insert), less, Python, a one-key prompt, a password prompt and `cat`. In each of those
programs, every byte that reached it was compared with what the sharer typed.

- **zsh**: the text is on the line 11 to 15 ms after Ctrl+Y, and doesn't run until Enter.
- **Seven hostile texts** (newline at the end, newlines inside, carriage return, end-of-paste
  code, our own fetch code plus Enter, control characters, terminal queries): the check refuses
  each. Forced past the check, each reached the edit line and none ran.
- **Look-alikes**: a Cyrillic а is allowed and marked. A zero-width space and a right-to-left
  override are refused; zsh would have shown them as `<200b>` and `<202e>`.
- **Timing**: Ctrl+Y just as `cat` starts (20 tries) and over typed-ahead commands (10 tries)
  never ran the suggestion or leaked it into `cat`.
- **Without the key**, a script calling `take` gets nothing. A faked prompt mark is ignored.
- **Typing it in instead would be unsafe.** With no Enter at all, `yes | head` answered a
  one-key "Delete everything? y/N" prompt, and `chmod +x run.sh` put vim in insert mode.
- **macOS's own bash is 3.2.57** and can't take a suggestion: with the integration forced on,
  the key arrived but the line stayed empty and nothing ran. It gets Copy.

**Found:** Enter in the same breath as Ctrl+Y would run a command nobody had read. The spike
helper drops Enter for 500 ms after a fetch. That worked in all three zsh set-ups.

## 3. Size, CPU and bandwidth

`yapp-term`, stripped, built like a release: **687,472 bytes**. It lacks hiding, redaction and
real error handling, so expect somewhat more. The terminal was 120×40.

| What ran | CPU (one core) | Most memory | Terminal output | Sent | Updates/s |
|---|---|---|---|---|---|
| zsh, nothing happening | 0.03% | 2.9 MB | 0 | 0.03 KB/s | 0.2 |
| Typing commands | 0.10% | 3.1 MB | 0.3 KB/s | 0.8 KB/s | 6.8 |
| htop-like, every 1.5 s | 0.05% | 3.5 MB | 3.0 KB/s | 4.8 KB/s | 0.8 |
| htop-like, 10 a second | 0.44% | 3.6 MB | 43 KB/s | 60 KB/s | 9.5 |
| vim, scrolling a coloured file | 0.35% | 3.9 MB | 21 KB/s | 67 KB/s | 4.9 |
| Build log, 10,000 lines in 27 s | 1.6% | 23 MB | 28 KB/s | 37 KB/s | 19.7 |
| 232 MB printed in 15 s | 106% | 24 MB | 15 MB/s | 67 KB/s | 6.7 |

- "Sent" is what the sharer uploads once; LiveKit passes it to each viewer.
- **vim reaches the 64 KB/s limit** at ten keys a second, so viewers saw 4.9 updates a second.
  Scrolling inside vim changes every row, and we send three times what vim printed.
- **Speed for the sharer**, printing 100 MB, three runs each: `cat` alone 44 to 84 MB/s, through
  the helper without the grid 57 to 70, sharing 41 to 43. So a flood gets slower, by roughly a
  third against the average of `cat` alone. Nothing else here comes near that rate.

## 4. Delay, joining late, falling behind

All on one machine, so add the network's own delay.

- **Output to a viewer's screen**: 5.2 ms median, 6.5 ms at the 95th percentile, 101 ms once in
  295. Of that, 3.8 ms passes before the app has it (the helper waits 3 ms for more output).
- **Joining late**: the whole screen and up to 200 lines, 1 to 18 ms after asking.
- **Same screen**: the first viewer ended with exactly the sharer's screen in every run, and so
  did the late one whenever the program was still running when they joined.
- **Frozen for 8 s**: LiveKit had kept the packets; current again after 5 to 7 ms.
- **Frozen for 20 s during a build log**: LiveKit reconnected, the viewer saw the gap, asked for
  a fresh screen, and was current 36 ms after waking.
- **Frozen for 40 s while typing**: a gap 0.5 s after waking, then it followed again. For the
  frozen viewer only the last row and number were looked at, not the whole screen.
- **Random output** (400 runs of 200 steps, with resizes, wide characters, scroll regions and the
  alternate screen): viewer and sharer equal at every step, also after joining halfway.
- **Clipboard codes, titles, links and queries** a program printed didn't reach viewers.

**Found:** the spike sent each fresh screen to everyone. In the 20 s run the first viewer, who
had missed nothing, ended with 1,126 lines of scrollback instead of the 5,000 kept in the run
before, most likely because of that. It must go only to whoever asked.

## 5. Not tested

- **bash 4+, fish, PowerShell, tmux and the real htop**: not on this Mac, and nothing was
  installed. The htop rows come from a script that redraws a similar coloured screen.
- **Linux, Windows and ConPTY.** The plan had ConPTY in this slice; it moves to slice 9.
- **A real network**, more than three viewers, and people's own zsh set-ups and plugins.
- **SSH.** It should pass through like any program.

## 6. What changes in the plan

1. **The data right is given live**, as designed. No wider pass is needed.
2. **Old tokens**: the 15-second check of rooms against seats also compares the data right and
   takes it back. Viewers' apps already ignore data from anyone not marked as sharing, and
   that is what protects them in between. Slice 1.
3. **`allow_data` always sends the full permission set**, with a test. Slice 1.
4. **Enter is dropped for half a second after a fetch.** Slice 6.
5. **A fresh screen goes only to whoever asked.** Slices 2 and 3.
6. **Scrolling inside a full-screen program** should be sent as "rows moved" and not as every
   row again. Slice 3 measures it before considering a binary form.
7. **bash 4+ and fish are tested on Linux in slice 6**, and each shell offers suggestions only
   once its tests pass. Until then it gets Copy. PowerShell and ConPTY are slice 9.

## 7. Licences

`alacritty_terminal` 0.26.0 adds exactly seven crates to our lock file. `cargo deny check` with
our `deny.toml` passes on the spike's workspace (offline, advisory list of 22 December).

| Crate | Licence |
|---|---|
| `alacritty_terminal` 0.26.0 | Apache-2.0 |
| `vte` 0.15.0 | Apache-2.0 or MIT |
| `cursor-icon` 1.2.0 | MIT, Apache-2.0 or Zlib |
| `home` 0.5.12 | MIT or Apache-2.0 |
| `miow` 0.6.1 (Windows only) | MIT or Apache-2.0 |
| `rustix-openpty` 0.2.0 | Apache-2.0 with LLVM exception, Apache-2.0 or MIT |
| `signal-hook` 0.4.6 | MIT or Apache-2.0 |

All seven contain `unsafe` code, which wasn't reviewed.
