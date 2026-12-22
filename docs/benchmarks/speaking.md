# Someone speaking: what is drawn again

In a call, who speaks and how loud changes many times a second. Until now each change drew
the whole window again. Now the rail, the sidebar, the messages and the side panel keep
what they drew (`sections.rs`), and a layer over the sidebar draws the lit faces alone
(`lit_faces.rs`).

| Machine | `mac-m5pro`: Apple M5 Pro (15 cores), 24 GB, macOS 27 |
|---|---|
| Build | `cargo test` (debug, not release: read the two rows against each other, not as the app's own times) |
| Scene | 1440×900; you and 30 others in one voice room, a channel with 60 messages open beside it |
| What | 500 changes of who speaks, each from the event to the window's scene being ready; GPUI's test platform, so no GPU time |
| When | 2026-12-22, with other builds running on the same Mac |

| | median | p95 | max |
|---|---|---|---|
| Everything drawn again, as before | 9.75 ms | 11.04 ms | 13.38 ms |
| Only the rings | **1.18 ms** | 1.81 ms | 2.79 ms |

The composer and the stage are still laid out with each change. That the sidebar and the
messages aren't is a test, which runs every time
(`someone_speaking_draws_neither_the_sidebar_nor_the_messages`, with 1, 5 and 30 others).

To run it:

```sh
YAPP_MEASURE_SPEAKING=1 cargo test -p yapp-gpui --bin yapp-gpui -- --nocapture someone_speaking_among_thirty
```
