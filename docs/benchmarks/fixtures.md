# Benchmark fixtures

Benchmarks run against generated data, never against real conversations. The data must
be identical on every machine. `crates/fixtures` generates it from a versioned spec and a
seed:

- All randomness comes from one ChaCha8 stream (`rand_chacha`, pinned exactly), in a
  fixed order.
- Only raw `u64`s are drawn; all sampling is done in the crate, so a dependency update
  cannot change the stream.
- `FixtureData::digest()` is the SHA-256 of the messages as canonical JSON lines, in
  (channel id, seq, thread root, thread seq) order. The frozen digests are checked by the
  `frozen_v1_digest` and `frozen_v2_digest` tests.

A spec is never edited after it is frozen. Changing the data means creating spec v2, so
results recorded against v1 stay comparable.

## Spec v1

| Property | Value |
|---|---|
| Seed | `0x5941_5050` (1497452624) |
| Origin | `http://fixture.invalid` (never contacted) |
| Users | 50 (`user00`–`user49`) |
| Workspaces | 2: "Dev Collective" (6 channels) and "Studio North" (6 channels) |
| Messages | 120,000: `general` 100,000; 10 channels × 2,000; `archive` empty (exercises the empty state) |
| Body lengths | 70% 5–80 chars; 20% 80–400; 8% 400–2,000; 2% exactly 4,000 scalars (the maximum) |
| Overlays (independent) | 15% emoji (ZWJ families, skin tones, flags); 5% CJK; 3% RTL (Arabic and Hebrew, some mixed with LTR); 2% combining marks; 1% markup-like (`<script>`, `<img onerror>`) |
| Paragraphs | Bodies over 200 chars sometimes contain blank-line paragraph breaks (LF only) |
| Authors | Runs of 1–6 consecutive messages by the same author (adjacent runs can merge) |
| Gaps | 5 s–2 h between messages: 80% 5–120 s, 15% 2–30 min, 5% 30 min–2 h. `general` spans 2025-01-06 to roughly 2026-04, so day boundaries are crossed often |

Checked by `crates/fixtures/tests/determinism.rs`:

- the counts above;
- overlay and maximum-length shares within ±0.5 percentage points;
- gaps within 5 s–2 h;
- every body passes `MessageBody::parse` unchanged;
- the same seed always gives the same digest;
- the frozen digest;
- the fixture renders through `ClientHandle::open_offline` with 100,000 rows in
  `general` and no network.

The bodies are word salad from a fixed English vocabulary, plus the overlays. They test
layout, shaping and storage, not language realism. Twenty samples were reviewed by eye
before freezing (`cargo run --release -p yapp-fixtures --example sample`).

## Spec v2 (threads, 2026-12-15)

v1 plus threads in `general` (ADR-0015), for the threads benchmark guard
([threads.md](threads.md)). The threads are drawn from the same ChaCha8 stream after
every v1 message, so v2's users, workspaces, channels and channel messages are exactly
v1's; only the roots gain a thread summary.

| Property | Value |
|---|---|
| Seed | v1's |
| Threads | 2,001 in `general`: 2,000 messages with 1–30 replies each (uniform), and one with 5,000 (the first root drawn). Roots are drawn uniformly from `general`'s 100,000 messages, without repeats |
| Replies | 35,606, with no channel seq (`general` still has 100,000 channel rows); thread seqs count from 1 without gaps |
| Reply bodies, authors | as v1's bodies; each reply's author is drawn uniformly from the 50 users |
| Reply times | after the root, then after the reply before, with v1's gaps (5 s–2 h) |
| Summaries | on each root: `last_seq` and `reply_count` the reply count, the last reply's time, the last three distinct repliers newest first, `rev` 0 |
| Digest | `1f3d3b0489eb46ce2b048a3791b5f41da64af0e19f7af7444a1573c579aad10c` |

Checked by `crates/fixtures/tests/threads.rs`: v2's channel rows equal v1's (but for the
summaries), the thread counts and sizes above, gap-free thread seqs and summaries that
agree with them, replies after their roots, valid bodies, the frozen digest, and that
the fixture opens offline with 100,000 rows in `general` and 5,000 in its big thread.
Twenty replies were reviewed by eye before freezing
(`cargo run --release -p yapp-fixtures --example sample -- 20 v2`).

```
$ ./target/release/yapp-cli fixture build --spec v2 --out benchmarks/out/fixture-v2.sqlite3
```

## Recorded build (mac-m5pro, 2026-12-13)

```
$ cargo build --release -p yapp-cli
$ ./target/release/yapp-cli fixture build --out benchmarks/out/fixture-v1.sqlite3
spec           v1 seed 0x59415050 (1497452624)
digest         acd1c1486215149a531f448b3c52b8b37402c8b2dcde9544cf0b633f8311991f
users          50
workspaces     2
channels       12
messages       120000
generate       0.16 s
import (sqlite+fts) 7.82 s
file size      135553024 bytes (129.3 MiB)
```

- The import time is a single run on the reference machine (`docs/benchmarks/README.md`).
  It is a one-off setup cost, not a benchmark.
- Most of the file is the trigram full-text index, which supports CJK substring search.
  The message rows alone are much smaller.
- `benchmarks/out/` is git-ignored. Rebuild the database locally; its digest must match
  the one above.
