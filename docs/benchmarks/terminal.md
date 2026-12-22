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
| Key to screen, median of 1,000 | 0.086 ms | 0.147 ms |
| 95th percentile | 0.152 ms | 0.235 ms |
| 99th percentile | 0.457 ms | 0.508 ms |
| Printing 100 MB, three runs | 70, 77, 73 MB/s | 54, 55, 54 MB/s |

A key takes **about 0.06 ms longer**. Hiding has no part in that: the key's rows are from three
runs in turn without `yapp-term`, with the build before hiding and with this one (medians of
0.084 to 0.087, 0.149 to 0.153 and 0.144 to 0.148 ms). An earlier run had 0.052 and 0.096 ms,
which are without and with `yapp-term` too, and not before and after hiding.

- **A flood**: 100 MB in one go stayed shared in ten of ten new shares. With the first build
  of the hiding, three of four shares ended within four such floods, so its one good run with
  1 GB was luck. On a slower machine or with more at once a share can still end (not the
  shell). 1 GB wasn't repeated.
- **Looking for keys**, the grid alone, MB/s, one run each. Without it was measured before the
  grid got faster in floods (it draws fewer lines that nobody will see):

  | Output | 80 by 24, without | with | 250 by 70, without | with |
  |---|---|---|---|---|
  | A log | 60 | 63 | 49 | 54 |
  | One line that never ends | 57 | 26 | 66 | 41 |
  | A key on every line | 63 | 66 | 53 | 53 |
  | A colour for each letter | 91 | 76 | 95 | 94 |
  | A letter and back, in a short line | 212 | 29 | 210 | 12 |
  | The same in a wrapped line that fills the window: words | | 0.4 | | 0.3 |
  | … of `_KEY=x ` | | 0.3 | | 0.2 |
  | … of addresses, or one long key | | 0.2 | | 0.1 |
  | … after a private key (**worst found**) | | 0.1 | | 0.1 |

  Each look reads about 400 characters before the cursor and 400 after it, after a private key
  a few lines above too, and follows only a new key further. So the worst case takes about 0.02 ms a look, and a program that prints
  a few MB of it at once ends the share.
- **Key to the app**: 4.7 ms in the median, of which 3 ms is waiting for the rest of the screen.
- **Size**: 736,992 bytes, 66 KB of it for hiding.
- **Memory**, the outer and the inner process: 2.1 and 2.5 MB for a quiet shell (1.1 and
  1.4 in an earlier run), 2.1 and 7.1 MB after a log of 20,000 lines, 2.1 and 7.4 MB after
  20 MB.
- **Processor**: 0.01 s in all for starting and ten quiet seconds, 0.1 s for 1,000 keys.

Not measured: Linux, a real terminal app (iTerm, Terminal) and what it adds itself, and a
large window. The terminal here had 80 by 24 cells.
