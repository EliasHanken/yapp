# M0 server load results

**Status:** single-host loopback measurements on the dev Mac, one run per scenario.
These numbers show that the M0 server works at this load. They do **not** show regional
end-to-end latency: the network round trip here is ~0. No CI threshold is derived from
them (see `README.md`: stable multi-run baselines come first).

## Setup

| | |
|---|---|
| Machine | `mac-m5pro`: Apple M5 Pro, 24 GB, macOS 27.0.1 (26A434) |
| Topology | Load generator, server and Postgres on **one host**, sharing CPU. Loopback only (RTT ~0) |
| Server | `yapp-server` release build (thin LTO, `codegen-units=1`), default config: gateway queue 256 frames per connection, send limit 20 messages per 10 s per user, ping 20 s, idle timeout 60 s |
| Database | PostgreSQL 18.7 in Docker Desktop (VM: 15 CPUs, 13.7 GiB), a throwaway database per run |
| Data | `yapp-server seed --profile load --users 1000`: 100 private channels × 10 members, plus one public `hot` channel with all 1000 users |
| Limits | `ulimit -n 65536`, `kern.ipc.somaxconn 128` (connection setup is paced to ≤ 128 in flight) |
| Toolchain | rustc 1.100.0 |
| Command | `scripts/bench-server.sh` (60 s per scenario) |
| Raw output | `raw/mac-m5pro/2026-12-13-load-*.json`, `raw/mac-m5pro/2026-12-13-load-environment.txt` |

**Provenance.** The results come from two runs of `scripts/bench-server.sh`, minutes
apart on the same machine, with the same server build:

- `hot`, `reconnect_burst` and `restart` come from a full run at 04:34–04:39.
- `small` and `slow_consumer` come from a run at 04:41–04:43 (`SCENARIOS="small
  slow_consumer"`), so the p95 comparison uses one server process.

Between the two runs, only `slow_consumer`'s per-session outcome reporting was added to
`yapp-load`; the scenarios in the first run don't use it. Both runs used an uncommitted
working tree on top of `40bb840`. The `yapp-load` and script sources of the second run
were committed in `d69ba32`, and only a doc comment changed after it. The environment
file was rewritten by the second run, so it records only that run.

## What is measured

`yapp-load` opens one authenticated gateway WebSocket per seeded user (1000). Each one
resumes from the channels' current seq, so old history is not replayed. All 1000
connections must reach `ready` before traffic starts. Senders are chosen at random among
the users and post `load n=<nonce> t=<unix ns>` at a fixed aggregate rate. Like a client
outbox, they retry network errors and 5xx with the same `client_message_id` until acked.

- **post→ack:** HTTP `POST /v1/channels/{id}/messages` → 201, first attempts only. The ack
  is sent only after the database commit.
- **send→delivery:** the body's send timestamp → `message_created` received on each member's
  socket. Sender and receivers use the same host clock. Each message is counted once per
  receiving member.
- **commit→delivery:** the message's `created_at` → receipt. `created_at` is Postgres
  `now()`: the inserting transaction's *start*, on the Docker VM's clock. It is a little
  higher than true commit→delivery, and it inherits any VM clock offset.
- **lost:** acked seqs that some member of the channel never received, counted after a
  drain of up to 15 s. **Must be 0.**
- **duplicates:** one send (nonce) stored under two seqs, i.e. a double commit. **Must be 0.**
- **wire re-deliveries:** the same seq arriving again on one socket. The protocol allows
  this. After authenticating, the gateway sends `ready` first, and only then reads the
  user's channels, registers for live messages and replays from the resume cursor (in
  that order, ADR-0004). So `ready` means "authenticated", not "subscribed".
  `yapp-load` starts traffic at `ready`, and a message can arrive twice: once live, after
  registration, and again from the replay's database read. A message committed before
  registration arrives only from replay, so nothing is lost. client-core dedupes by seq
  (`INSERT OR IGNORE`). Re-deliveries are reported, not failed.
- **server RSS/CPU:** `sysinfo` samples of the server process once a second. CPU is a
  percentage of one core.

## Results

Latencies are in ms, as nearest-rank percentiles over every sample.

| Scenario | Rate (msg/s) | Deliveries/s | Lost | Dups | Re-deliv. | post→ack p50 / p95 / p99 | send→delivery p50 / p95 / p99 (max) | commit→delivery p95 | Server RSS max (MiB) | Server CPU mean / max |
|---|---|---|---|---|---|---|---|---|---|---|
| `small` | 200 | 2,000 | 0 | 0 | 0 | 2.79 / 3.31 / 4.93 | 2.79 / 3.30 / 4.94 (59) | 2.94 | 158 | 14 % / 17 % |
| `hot` (1000-member fan-out) | 20 | 20,014 | 0 | 0 | 36 | 8.26 / 12.3 / 16.1 | 11.1 / 16.5 / 18.9 (62) | 13.8 | 180 | 30 % / 44 % |
| `slow_consumer` | 200 | 2,000 | 0 | 0 | 0 | 2.80 / 3.33 / 4.89 | 2.80 / 3.32 / 4.91 (57) | 2.65 | 164 | 14 % / 18 % |
| `reconnect_burst` | 200 | 2,000 | 0 | 0 | 81 | 2.81 / 3.33 / 5.96 | 2.81 / 3.32 / 6.04 (380) | 2.60 | 214 | 15 % / 44 % |
| `restart` | 200 | 2,000 | 0 | 0 | 18 | 2.79 / 3.40 / 6.17 | 2.80 / 3.48 / 39.6 (2,193) | 2.73 | 209 | 14 % / 17 % |

All 1000 connections reached `ready` in 274–275 ms in every scenario (`connect_all_ms`). No posts failed, and
none were rate-limited.

### Per scenario

- **`small`:** 12,001 messages in 60 s, each delivered to 10 members.
- **`hot`:** 1,201 messages, each delivered to all 1000 connections (1.2 M deliveries). The
  36 wire re-deliveries were all the channel's first message, received just after
  `ready`: the resume overlap described above.
- **`slow_consumer`:** 10 extra sessions (users 0–9) said hello and never read their
  socket. Everyone else's send→delivery p95 was **3.316 ms against 3.299 ms in `small`
  (+0.5 %)**. The brief's limit is +20 %: **pass**. How the 10 sessions ended: 9 closed by
  the server without a close frame, 1 still open when read. At 2 msg/s per channel, a
  non-reading session receives about 120 frames in 60 s. That is far below the 256-frame
  queue, so the **queue-overflow eviction was not triggered here**: no `resync_required`
  was sent. The closes are consistent with the 60 s idle timeout, since a client that
  never reads never answers a ping, and the sessions were 70–80 s old when read. The
  overflow path itself (queue full → `resync_required` → close 4003, others unaffected) is
  covered by `apps/server/tests/gateway.rs::slow_consumer_is_disconnected_without_blocking_others`.
- **`reconnect_burst`:** at 30 s, all 1000 clients dropped their sockets at once and
  reconnected with their resume cursors while traffic continued. All 1000 were `ready`
  again in **379 ms**. Every message acked before the burst had reached every member
  1 ms later (380 ms total). The send→delivery maximum of 380 ms is the messages that
  were in flight during the burst.
- **`restart`:** at 30 s the server was killed with SIGKILL and restarted. The script
  returned once `/healthz` answered, 548 ms later. 56 posts were in flight, retried with
  their idempotency keys, and acked once. **Lost 0, duplicates 0** (each nonce has exactly
  one seq). Clients reconnected with backoff and resumed. The send→delivery max (2.2 s)
  and p99 (40 ms) are the messages caught by the restart.

## Against the targets (AGENT.md §12, proposed)

| Target | Here | Comment |
|---|---|---|
| 1,000 persistent authenticated connections | 1,000, all `ready` in < 0.3 s | At the rates above |
| Regional end-to-end committed delivery p95 ≤ 50 ms (stretch), under stated RTT | Loopback send→delivery p95 3.3 ms (`small`), 16.5 ms (`hot`) | **Not a regional result.** RTT is ~0. A regional figure needs the client in another network location and TLS (pending sign-off) |
| p50/p95/p99, throughput, errors, RSS, CPU | Reported | — |
| Database and queue latency | **Not measured** | Needs server-side instrumentation (M1) |
| Small channels, hot channel, reconnect burst, slow consumer, process restart | All run | — |
| Permission revoke under load | **Run 2026-12-14 (M1)**, `revoke` scenario, 30 s, same machine | 1000 connections at 200 msg/s; halfway through, 10 users leave their private channel (the server path an admin's removal takes too). Leaving → their socket closed (delivery stops): p50 70 ms, max 81 ms (n = 10; includes the leave request under load). Leaving → `channel_unavailable` after reconnecting: p50 343 ms, max 440 ms, most of it the load client's reconnect wait (random 0–250 ms). 10 of 10 told, 0 messages from the channel after that, 0 lost, 0 duplicates. Raw: `raw/mac-m5pro/2026-12-14-load-revoke.json` (with a `small` run from the same session for comparison). n = 10 is too few for a stable p95 |

## Friends: presence with 1,000 friends (2026-12-21)

The `presence_friends` scenario was added with Friends slice 1c (docs/plans/2026-12-20-friends.md, "Fan-out and performance"). It ran once, for 30 s, on the same machine, with a release build, using `scripts/bench-server.sh`'s steps minus `docker compose up`.

**Setup.** The seed is unchanged otherwise, but `load00000` is now friends with the other 999 users. All of them also share the `Load` workspace. So user 0's watcher query covers 999 workspace members and 999 friends, deduplicated: the plan's worst case. User 0 changes status every second, alternating online and do-not-disturb, during `small`-rate traffic.

**Result (200 connections).** All 1,000 users were seeded, so the watcher query runs at full size; only 200 of them connected.

| Measure | Result |
|---|---|
| Changes | 31, each reaching all 199 other sockets: 6,169 deliveries, 0 missing |
| Change ack (reads the watcher list, then fans out) | p50 3.9 ms, p95 5.9 ms, max 62 ms |
| Change → `presence.updated` | p50 3.8 ms, p95 5.7 ms, p99 128 ms |
| Messages | 0 lost, 0 duplicates; post→ack p95 8.6 ms |
| Server | CPU mean 22 %, RSS 68 MiB |

The 101 extra frames are user 0's device going idle and active on its own. They are reported, not failed.

Raw: `raw/mac-m5pro/2026-12-21-load-presence_friends.json`.

**1,000 connections: not a result.** The machine was at load average 12–19, with other builds running. Both `presence_friends` and plain `small` hit a reconnect storm:

- 5,231 and 3,191 gateway connects for 1,000 clients;
- server CPU around 400 %;
- post→ack p50 around 120 ms.

`presence_friends` then reported 1,800 changes missing. Those changes went out while sockets were reconnecting, and presence is only replayed through the snapshot.

The server log shows slow-consumer evictions. Each eviction's reconnect announces offline and online to the other 999 people in the workspace, so the evictions feed each other. That happens without friends too, and the plain `small` run is kept as evidence of it. It should be re-run on a quiet machine, and the per-connection presence fan-out in a 1,000-member workspace looked at. Since then: [crowd.md](crowd.md) finds it from about 260 people, and why.

Raw: `raw/mac-m5pro/2026-12-21-load-presence_friends-1000.json` and `raw/mac-m5pro/2026-12-21-load-small-1000-storm.json`.

## Caveats

- **One host.** The load generator (1000 sockets plus JSON decoding), the server and
  Postgres compete for the same CPU. Server CPU and RSS are the server process only.
  Postgres runs in the Docker VM and is not sampled.
- **One run per scenario.** No variance is reported. The shape of the numbers (p95 within
  ~1 ms across the `small`-rate scenarios) matched four 10 s trial runs of `small`
  earlier, but those trials are not recorded as results.
- **Loopback and no TLS.** Real networks add RTT, loss and TLS cost. `yapp-load` refuses
  any non-loopback server, because session tokens would travel in cleartext.
- **Server RSS** includes the allocator's retained memory after the reconnect and restart
  bursts. It is not a steady-state budget.
- **The rates are modest.** M0 measures correctness under the stated load, not the
  maximum throughput. Saturation tests come later.
