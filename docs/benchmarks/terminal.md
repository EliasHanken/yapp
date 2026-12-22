# What yapp-term costs the person who shares

Measured on 2026-12-22 on `mac-m5pro` (Apple M5 Pro, macOS 27.0.1), rustc 1.100.0, with the
shipping build (`--profile dist`), with hiding of keys (slice 5).
[Raw output](raw/mac-m5pro/2026-12-22-terminal.txt). Other work was running on the machine.
Run it again with:

`cargo test --profile dist -p yapp-term --test measure -- --ignored --nocapture`

`cargo test --profile dist -p yapp-term --bin yapp-term -- --ignored --nocapture` for the grid alone.

One process plays the terminal window and the app, around the real `yapp-term`. A program in
the terminal prints back each key it reads, as an editor does.

| | Without | Sharing |
|---|---|---|
| Key to screen, median of 1,000 | 0.052 ms | 0.096 ms |
| 95th percentile | 0.101 ms | 0.251 ms |
| 99th percentile | 0.250 ms | 0.647 ms |
| Printing 100 MB, three runs | 73, 83, 73 MB/s | 56, 56, 56 MB/s |

Without hiding, earlier runs had 0.025 to 0.03 ms between the medians; this one has 0.044 ms.
Output goes to the window before anyone looks for keys in it, so the difference is more likely
the other work on the machine, but that isn't proven. A key takes **up to 0.05 ms longer**.

- **A flood**: 1 GB in one go (51 MB/s) was shared to its end.
- **Looking for keys**, the grid alone, MB/s without and with it, one run each:

  | Output | 80 by 24 | 250 by 70 |
  |---|---|---|
  | A log | 60 → 48 | 49 → 45 |
  | One line that never ends | 57 → 24 | 66 → 35 |
  | A key on every line | 63 → 53 | 53 → 46 |
  | A colour for each letter | 91 → 66 | 95 → 66 |
  | A letter and back, again and again (worst found) | 212 → 19 | 210 → 10 |

  So hundreds of MB of the slow kinds at once can end the share (not the shell).
- **Key to the app**: 4.6 ms in the median, of which 3 ms is waiting for the rest of the screen.
- **Size**: 703,936 bytes, 33 KB of it for hiding.
- **Memory**, the outer and the inner process: 2.1 and 2.5 MB for a quiet shell (1.1 and
  1.4 in an earlier run), 2.1 and 5.1 MB after a log of 20,000 lines, 2.1 and 9.4 MB after
  100 MB.
- **Processor**: 0.01 s in all for starting and ten quiet seconds, 0.1 s for 1,000 keys.

Not measured: Linux, a real terminal app (iTerm, Terminal) and what it adds itself, and a
large window. The terminal here had 80 by 24 cells.
