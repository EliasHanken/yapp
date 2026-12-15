# Threads benchmark guard (fixture v2 against v1)

Slice 2 of the threads plan ([plans/2026-12-15-threads.md](../plans/2026-12-15-threads.md)):
before more is built on the threads data model (ADR-0015), check that threads don't slow
down the channels, and that a long thread opens within the switch budget. Fixture v2 is
v1 plus 35,606 thread replies in `general`, one thread of 5,000 among them
([fixtures.md](fixtures.md)).

## Budgets

| What | Budget (p95) | Measured by |
|---|---|---|
| Channel switch, painted | ≤ 50 ms, and no worse than v1 beyond run-to-run noise | `--bench-switch` on v2 and v1, same build |
| Open a cached thread of 5,000 replies, painted | ≤ 50 ms (the switch budget) | `--bench-thread` on v2 |
| Channel scroll frame | ≤ 16.7 ms | `--bench-scroll` on v2 |
| The cache's part of a switch into `general`, and of a thread open | ≤ 10 ms (a fifth of the painted budget) | `budgets` guard |
| The cache's part of a scroll window (128 rows) | ≤ 3.3 ms (a fifth of a frame) | `budgets` guard |

"Beyond noise" in the guard: more than 25 % slower than v1, and more than 0.3 ms.

## The guard

`crates/fixtures/tests/budgets.rs` builds v1 and v2 caches from the generator and checks,
on the same build and without a window:

- `v2_threads_keep_channels_as_fast_as_v1`: a switch back into `general` (refresh its
  kept view and read the newest 128 rows) and a scroll window of 128 rows in its middle,
  p95 over 100 runs, v2 against v1 and against the budgets above;
- `v2_opens_its_5000_reply_thread_within_budget`: opening the busiest thread's view and
  reading its newest 128 rows, p95 over 100 runs.

They are ignored in the normal test run, as the other performance budgets are; run them
with:

```sh
cargo test --release -p yapp-fixtures --test budgets -- --ignored --test-threads 1 --nocapture
```

## Measured without a window (mac-m5pro, 2026-12-15)

The screen was locked, so GPUI ran no frames and the painted benchmarks could not run.
These are the cache's parts only. Raw output, commits and commands:
[raw/mac-m5pro/2026-12-15-threads-probes.txt](raw/mac-m5pro/2026-12-15-threads-probes.txt).
Two rounds; each figure below is round 1 / round 2.

**Channel switches** (`switch_probe`, median ms over 38 switches into each channel):

| Into | main, v1 | this branch, v1 | this branch, v2 |
|---|---|---|---|
| `general`: refresh kept view | 1.941 / 1.968 | 1.942 / 1.910 | 1.891 / 1.860 |
| `general`: new `ListState` | 0.377 / 0.400 | 0.351 / 0.371 | 0.346 / 0.342 |
| each other channel: refresh | 0.051–0.060 / 0.053–0.064 | 0.049–0.056 / 0.049–0.057 | 0.048–0.056 / 0.048–0.055 |

No change: thread replies have no channel seq, so they are outside the `messages_live`
index that the refresh counts, and the summary join (`LEFT JOIN threads` in the row
query) is a primary-key lookup.

**Opening the 5,000-reply thread** (`thread_probe`, 200 opens, ms):

| | open view | new `ListState` | newest 128 rows | total |
|---|---|---|---|---|
| p50 | 0.853 / 0.850 | 0.018 / 0.018 | 0.119 / 0.117 | 0.993 / 0.986 |
| p95 | 0.896 / 0.883 | 0.024 / 0.020 | 0.132 / 0.128 | 1.041 / 1.032 |

**The guard** (p95 ms): switch into `general` v1 2.061, v2 2.234; scroll window v1 0.109,
v2 0.128; thread open 1.049. All within budget and noise.

**Local search** (`search_probe`, 20 hits, p50 ms over 50 runs):

| Query | main, v1 | this branch, v1 | this branch, v2 |
|---|---|---|---|
| `latency` | 17.3 / 17.9 | 17.2 / 18.1 | 22.6 / 23.8 |
| `release notes` | 11.7 / 12.1 | 11.4 / 11.6 | 15.3 / 16.7 |
| `rollback` | 17.2 / 17.9 | 17.1 / 17.5 | 22.7 / 23.6 |
| `テスト` | 0.37 / 0.43 | 0.37 / 0.39 | 0.50 / 0.50 |

Search is about 30 % slower on v2, in proportion to the rows it ranks: thread replies are
in the text index (v2 has 30 % more rows), and local search drops them only after ranking
(`thread_root IS NULL`, until slice 7 shows them). It has no budget yet; slice 7, which
makes them findable, should set one. Main and this branch agree on v1, so slice 1 changed
nothing here.

## Not measured yet: the painted benchmarks

They need an unlocked, awake screen. On the reference Mac, from the repository root:

```sh
MODES="switch" scripts/bench-desktop-mac.sh                          # v1: switch ×5
SPEC=v2 MODES="switch thread scroll" scripts/bench-desktop-mac.sh   # v2, same build
```

The second builds `benchmarks/out/fixture-v2.sqlite3` if it's missing. Reports land in
`raw/mac-m5pro/<date>-gpui-switch.json`, `<date>-gpui-v2-switch.json`,
`<date>-gpui-v2-thread.json` and `<date>-gpui-v2-scroll.json`; compare `painted_p95_ms`
(switch, thread) and `frame_p95_ms` (scroll) with the budgets above, and v2's switch with
v1's, per channel in `switch_by_channel`.
