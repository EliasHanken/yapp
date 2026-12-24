# Why switching into `general` is slow (issue #71)

On Windows (`win-markus`, #70), 20 of the switch benchmark's 200 switches take about 40 ms
in every run, while the rest take about 3 ms. The benchmark visits each of its 10 channels
20 times, so the suspect was every switch into `general`, the fixture's 100,000-message
channel. The other nine have 2,000 messages each. This note is what a switch into
`general` does that other switches don't, measured on `mac-m5pro` on 2026-12-15.

## What a switch does

`Shell::select_channel` (`apps/desktop-gpui/src/shell.rs`) runs on the UI thread before
the next frame:

1. It keeps the view of the channel being left in `views`, and takes the target's kept
   view out of it (`views.rs`). A first visit opens the view instead: it reads every live
   `seq` of the channel, about 5 ms for 100k rows.
2. It refreshes the kept view (`TimelineView::refresh`, `crates/client-core/src/cache/view.rs`).
   This reads the new rows after the newest `seq` it holds, the local rows, and a
   `count(*)` of the channel's live rows, which detects backfill and deletions.
3. It builds a new `MessageList`, with a new GPUI `ListState` that has one entry per row,
   and drops the old one.
4. The rest is the same for every channel, or runs off the UI thread: drafts, read
   state, typing and pins. In fixture mode, emoji, stickers and members are skipped.

Only steps 1 to 3 grow with the size of the channel.

## Measured on the Mac

`examples/switch_probe` repeats the benchmark's round-robin and times steps 2 and 3 per
target channel, with no window. Raw output:
`raw/mac-m5pro/2026-12-15-switch-probe-{before,after}.txt`.

| Median, ms | refresh kept view | new `ListState` | drop the list left |
|---|---|---|---|
| into `general` | **9.71** | 0.51 | 0.00 |
| into each other channel | 0.20–0.25 | 0.01 | 0.00 (0.20 into `development`, which leaves `general`) |

Almost all of a switch into `general` is the refresh's `count(*)`. Its `NOT deleted` is
not in any index, so SQLite reads every one of the channel's 100,000 rows. Measured with
the `sqlite3` shell on the fixture:

| `count(*)` for `general` | real | user | sys |
|---|---|---|---|
| first time after opening | 315 ms | 8 ms | 29 ms |
| repeated | 10.9 ms | 6.2 ms | 4.7 ms |
| without `NOT deleted` (index only) | 1.9 ms | 1.4 ms | 0.5 ms |

The `messages` table is 11,396 pages of 4 KB (about 45 MB), and `general`'s rows are
most of them. SQLite's page cache is 2 MB by default (the app doesn't change it; the
`sqlite3` shell used 8 MB). So every switch into `general` reads its rows' pages from the
OS again: that is the `sys` time. The frame
benchmark on the Mac (`raw/mac-m5pro/2026-12-13-gpui-switch.json`) agrees: p95 7.7 ms
and p99 9.1 ms, against a p50 of 2.1 ms, so its slowest tenth is about this size.

**Not measured:** per-channel times from `--bench-switch` itself. This session's screen
was locked, and macOS runs no frame callbacks then, so the app never got past startup.
That stall left an empty `stderr.log` with no "switch 1/200" line, which is exactly the
trace #72 asked for.

## The fix (cache schema v17)

A partial index of the rows a view lists:
`messages_live ON messages (channel_id, seq) WHERE seq IS NOT NULL AND NOT deleted`.
With it, the count and the `seq` lists read only the index (`DeferredSeek` with no column
read: the table is never touched).

| Median, ms | before | after |
|---|---|---|
| refresh into `general` (probe, fixture) | 9.71 | 1.84 |
| refresh into the others (probe, fixture) | 0.20–0.25 | 0.05–0.06 |
| `count(*)` for `general` (sqlite3 shell) | 10.9 | 1.7, sys ≈ 0 |
| `refresh` of 100k rows (`channel_view_100k_rows_refresh_under_budget`) | 9.3 | 2.2 |

Cost: 3.4 MB more on disk for the fixture, and a one-time 0.39 s to build the index when
an existing cache is opened by the new build. `refresh` still counts the channel's rows,
now in the index: about 2 ms per 100k rows, so a channel with a million messages would
pay about 20 ms. An exact per-channel count kept up to date by triggers would make it
O(1). That is not worth doing until a channel that size exists.

**It came back once** (2026-12-17 to 24, #237): the condition for deleted messages whose thread
still has replies was an OR, which doesn't fit the partial index, so SQLite read every message
again. They're asked for on their own now. Same Mac, busy with builds, 100k rows, release:

| Median, ms | with the OR | on their own |
|---|---|---|
| `refresh` | 15.7–18.4 | 3.0 |
| `open_channel` (one run each) | 16.7–17.9 | 6.7 |

The budget tests only run by hand. A plain test now reads SQLite's plan for both queries
(`a_channel_is_counted_and_listed_without_reading_its_messages`).

## Hypothesis for Windows

The same `count(*)`, made several times slower by how Windows serves reads. SQLite's
Windows VFS reads each 4 KB page with its own `ReadFile` call, and each call passes the
file-system filter drivers (Defender's real-time scan among them). On the Mac, about
5 ms of the 11 ms is already `sys` time. On Windows the ~9,500 page reads could plausibly
add up to the measured ~40 ms, and nothing else in a switch grows with the channel by
that much. If this is right, switches into `general` drop to a few ms with v17, like the
other channels.

What would disprove it: `general` stays slow after the fix (then look at the `ListState`
rebuild, or at layout and paint), or the slow switches turn out to be into another
channel.

## What Markus should run next

On the PR branch, with two copies of the fixture. The new build upgrades the cache it
opens to v17, and the old build refuses a v17 cache.

```powershell
git fetch origin perf/bench-per-channel-switch
Copy-Item benchmarks\out\fixture-v1.sqlite3 $env:TEMP\fx-before.sqlite3
Copy-Item benchmarks\out\fixture-v1.sqlite3 $env:TEMP\fx-after.sqlite3
$out = "docs\benchmarks\raw\win-markus"

# Before the fix: per-channel times and the cache-only probe.
git checkout f7c2d88
cargo build --release -p yapp-gpui -p yapp-bench
cargo run --release -p yapp-gpui --example switch_probe -- $env:TEMP\fx-before.sqlite3 | Out-File -Encoding utf8 "$out\switch-probe-before.txt"
.\target\release\yapp-bench.exe desktop --app target\release\yapp-gpui.exe --fixture $env:TEMP\fx-before.sqlite3 --machine win-markus --runs 5 --mode switch --out "$out\gpui-switch-before.json"

# After the fix.
git checkout origin/perf/bench-per-channel-switch
cargo build --release -p yapp-gpui -p yapp-bench
cargo run --release -p yapp-gpui --example switch_probe -- $env:TEMP\fx-after.sqlite3 | Out-File -Encoding utf8 "$out\switch-probe-after.txt"
.\target\release\yapp-bench.exe desktop --app target\release\yapp-gpui.exe --fixture $env:TEMP\fx-after.sqlite3 --machine win-markus --runs 5 --mode switch --out "$out\gpui-switch-after.json"
```

Each `yapp-bench` run prints a per-channel table, slowest first, and writes
`switch_by_channel` into the JSON. Its `*.stderr.log` holds the app's stderr. The
hypothesis holds if the "before" table has `general` at about 40 ms and the probe shows
most of that in "refresh kept view", and if both drop to a few ms "after".
