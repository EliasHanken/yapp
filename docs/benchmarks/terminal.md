# What yapp-term costs the person who shares

Measured on 2026-12-22 on `mac-m5pro` (Apple M5 Pro, macOS 27.0.1), rustc 1.100.0, with the
shipping build (`--profile dist`), after the fixes from the security review.
[Raw output](raw/mac-m5pro/2026-12-22-terminal.txt). Other work was running on the machine.
Run it again with:

`cargo test --profile dist -p yapp-term --test measure -- --ignored --nocapture`

One process plays the terminal window and the app, around the real `yapp-term`. A program in
the terminal prints back each key it reads, as an editor does.

| | Without | Sharing |
|---|---|---|
| Key to screen, median of 1,000 | 0.064 ms | 0.093 ms |
| 95th percentile | 0.099 ms | 0.137 ms |
| 99th percentile | 0.291 ms | 0.291 ms |
| Printing 100 MB, three runs | 121, 101, 102 MB/s | 49, 58, 52 MB/s |

Earlier runs had 0.025 ms between the medians. So a key takes about **0.03 ms longer**.

- **A flood**: 1 GB in one go (42 MB/s) was shared to its end. The grid alone reads 47 MB/s at
  80 by 24 and 35 MB/s at 250 by 70, one run each, so in a large, fast window a flood of
  hundreds of MB can end the share (not the shell).
- **Key to the app**: 4.6 ms in the median, of which 3 ms is waiting for the rest of the screen.
- **Size**: 670,848 bytes.
- **Memory**, the outer and the inner process: 1.1 and 1.4 MB for a quiet shell (2.1 and 2.4
  in earlier runs), 1.1 and 4.3 MB after a log of 20,000 lines, 1.1 and 8.7 MB after 100 MB.
- **Processor**: 0.01 s in all for starting and ten quiet seconds, 0.1 s for 1,000 keys.

Not measured: Linux, a real terminal app (iTerm, Terminal) and what it adds itself, and a
large window. The terminal here had 80 by 24 cells.
