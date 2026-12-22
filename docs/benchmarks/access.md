# Who can read a channel: the cost of the rule

`authz::readable_predicate!` is in every query that shows someone a message, so it's
measured whenever it changes. Targets, from
[plans/2026-12-22-roles-and-permissions.md](../plans/2026-12-22-roles-and-permissions.md):
someone's readable channels within 5 ms at p95 in the largest workspace we allow, and
search and history no more than 10 % slower than before.

## Channel bans (slice 5, mac-m5pro, 2026-12-22)

Postgres in Docker, one connection, prepared statements, `pgbench` for 3 s each, two
rounds, while other builds ran on the machine: the ratios say more than the times. The
first round is shown; in the second, search was 36 / 73 before and 30 / 62 as built. One
workspace of 1,000 members with 500 channels, a fifth of them private with half the
members each; 200,000 messages; 25,000 bans, 20 of them on the person asking. The search
matches 44,000 messages.

| Median / p95, ms | Before | As first written (`NOT EXISTS`) | As built (`EXISTS … IS NOT TRUE`) |
|---|---|---|---|
| All channels someone reads | 0.26 / 0.38 | 0.67 / 0.92 | 0.27 / 0.39 |
| One channel (every post, history page, file) | 0.08 / 0.15 | 0.09 / 0.16 | 0.07 / 0.13 |
| Search | 24.9 / 29.5 | 63 / 73 (against 36 / 46 in its own round) | 25.4 / 28.9 |
| Everyone who reads a channel | 0.16 / 0.19 | 0.95 / 15 | 2.1 / 3.0 |

`NOT EXISTS` becomes a join, which Postgres put after the messages: each of the 44,000 was
compared with each of the person's bans. Written as a value, it's worked out with the rest
of the channel's rule, once a channel.

"Everyone who reads a channel" is asked when a topic, name or slow mode changes, when a
room ends, and for the list of members. It used to be the workspace's members without a
rule; now each of them is asked about, which costs 2 µs a person. Its first form read the
members of every channel on the server for a private one (the 15 ms).

Not measured: the painted app, and the `reconnect_burst` load scenario. Keeping someone out
closes no connection of a current app, so it causes no reconnects.
