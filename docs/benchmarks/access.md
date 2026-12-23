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

**With the bots of people kept out** (the rule as it is now; `bot_keepers`, 60 bots, each
held by someone with 25 bans), measured later, average ± deviation of 2 s, two rounds:

| ms | Before channel bans | A person | A bot |
|---|---|---|---|
| All channels someone reads | 0.25 ± 0.08 / 0.27 ± 0.07 | 0.32 ± 0.09 / 0.32 ± 0.09 | 0.20 ± 0.06 / 0.24 ± 0.07 |
| One channel | 0.05 ± 0.03 / 0.07 ± 0.03 | 0.08 ± 0.04 / 0.08 ± 0.04 | 0.09 ± 0.05 / 0.08 ± 0.05 |
| Search | 33.4 ± 3.5 / 30.5 ± 3.3 | 35.6 ± 3.3 / 33.6 ± 2.5 | 37.3 ± 6.3 / 33.8 ± 4.4 |
| Everyone who reads a channel | 0.21 ± 0.07 / 0.20 ± 0.06 | 7.4 ± 1.7 / 6.7 ± 0.7 | |

Search is 7 to 10 % slower for a person, at the edge of the target, on a search that
matches a fifth of all messages.

"Everyone who reads a channel" is asked when a topic, name or slow mode changes, when a
room ends, and for the list of members. It used to be the workspace's members without a
rule; now each of them is asked about, which costs about 7 µs a person. Its first form read the
members of every channel on the server for a private one (the 15 ms).

Not measured: the painted app, and the `reconnect_burst` load scenario. Keeping someone out
closes no connection of a current app, so it causes no reconnects.

## Channels a role opens (slice 7, mac-m5pro, 2026-12-23)

The same workspace, people, messages and bans, with 50 custom roles, each of about 40
people; half the private channels list up to five of them, and the person asking holds 20.
Average of 3 s, two rounds, while other builds ran:

| ms | Before | As built |
|---|---|---|
| All channels someone reads | 0.50 / 0.47 | 1.05 / 1.02 |
| One channel | 0.14 / 0.16 | 0.17 / 0.11 |
| Search | 39.6 / 34.6 | 40.8 / 36.7 |
| Everyone who reads a channel | 5.4 / 5.2 | 6.7 / 6.5 |

All of someone's channels takes twice as long and stays well within 5 ms: a role is looked
up only for private channels they weren't added to. Search is 3 to 6 % slower.
