# What yapp-term costs the person who shares

Measured on 2026-12-22 on `mac-m5pro` (Apple M5 Pro, macOS 27.0.1), rustc 1.100.0, with the
shipping build (`--profile dist`). [Raw output](raw/mac-m5pro/2026-12-22-terminal.txt). Other builds were running, which shows in the slowest one in twenty
keys, with and without `yapp-term`. Run it again with:

`cargo test --profile dist -p yapp-term --test measure -- --ignored --nocapture`

One process plays the terminal window and the app, around the real `yapp-term`. A program in
the terminal prints back each key it reads, as an editor does.

| | Without | Sharing |
|---|---|---|
| Key to screen, median of 1,000 | 0.069 ms | 0.095 ms |
| 95th percentile | 2.4 ms | 2.2 ms |
| 99th percentile | 16.8 ms | 18.1 ms |
| Printing 100 MB, three runs | 58, 73, 74 MB/s | 41, 65, 77 MB/s |

An earlier run with 2,000 keys had 0.059 and 0.084 ms in the median, and 0.107 and 0.141 ms
at the 95th percentile. So a key takes about **0.025 ms longer**.

- **Key to the app**: 4.6 ms in the median, of which 3 ms is waiting for the rest of the screen.
- **Size**: 670,848 bytes.
- **Memory**, the outer and the inner process: 2.1 and 2.4 MB for a quiet shell, 2.1 and 5.0 MB
  after a log of 20,000 lines, 2.1 and 9.4 MB after 100 MB of output.
- **Processor**: 0.01 s in all for starting and ten quiet seconds, 0.1 s for 1,000 keys.

Not measured: Linux, a real terminal app (iTerm, Terminal) and what it adds itself, and a
large window. The terminal here had 80 by 24 cells.
