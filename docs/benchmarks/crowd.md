# How many people one small server carries

For whoever hosts YAPP and wonders what to rent, and for us: what gives way first
([#747](https://github.com/EliasHanken/yapp/issues/747)). Measured 2026-12-26 with made-up people.

**In short, for a machine with 2 processors and 4 GB** that runs everything (Postgres, Caddy, LiveKit
and the YAPP server), with everyone in one community:

- **Up to 200 people online at once: fine**, also with four calls and a shared screen going, and also
  when the machine is about half as fast.
- **From about 260, a restart of the server can lock people out for a while.** When everyone
  connects again at the same moment, their apps can be thrown out over and over. This is what
  gives way first, and it isn't the machine: it's a limit in the server (below). Corrected since, in
  [#849](https://github.com/EliasHanken/yapp/pull/849).
- **500 is fine on an ordinary evening, 700 isn't:** the processors are full, and a message takes
  3 seconds.
- **Memory was never short:** at most 1.4 of the 4 GB.

"Online" is people with the app open, not members.

## What was measured

`scripts/bench-crowd.sh` puts all that a rented server runs in one container that gets two processors
and 4 GB. `yapp-load --scenario crowd` is the people, on the two other processors of the same
computer. Each has their own connections, over TLS. On average, each of them:

- writes a message every 30 seconds, half of them in the same channel, typing first;
- closes and opens the app every 10 minutes. It then asks for what client-core was seen to ask for;
- if they're among the quarter who are ever in calls, or the tenth who play, comes or goes every
  5 minutes. In a call, the app also tells its round trip every 5 seconds;
- if they're among the third who have the busiest channel open, marks it as read as messages come.

These habits are a guess at a lively evening, not taken from real people. Then everyone loses the
internet at once and comes back, as when the server restarts. Every channel is public, so everybody's
app hears of everything: a server split into smaller communities has less to do.

## An ordinary evening

30 seconds each, one run. Times are the 95th percentile. Processor use is of 200 %, for the
whole machine.

| People | Messages a second | A message reaches the others | Opening the app | Processors | Memory |
|---|---|---|---|---|---|
| 100 | 3.4 | 27 ms | 59 ms | 22 % | 0.7 GB |
| 200 | 6.8 | 33 ms | 44 ms | 45 % | 0.8 GB |
| 260 | 7.5 | 53 ms | 103 ms | 63 % | 1.0 GB |
| 300 | 10.6 | 49 ms | 142 ms | 79 % | 1.0 GB |
| 500 | 16.0 | 132 ms | 133 ms | 136 % | 1.1 GB |
| 700 | 22.0 | **3,285 ms** | **6,635 ms** | 197 % | 1.4 GB |
| 1,000 | | | | | |

1,000 never all got in, coming 25 a second. No message was lost in any run, also when it was slow.

**Livelier:** 100 people who do everything 10 times as often (33 messages a second) still have messages
in 52 ms. At 20 times (62 a second) it takes 363 ms.

**A slower machine.** The same with 1.1 processors' worth of time instead of 2: our estimate of the
CX23 at Hetzner that [ADR-0017](../adr/0017-public-server-operations.md) picked (see the end).

| People | A message reaches the others | Opening the app |
|---|---|---|
| 100 | 29 ms | 46 ms |
| 200 | 37 ms | 66 ms |
| 260 | 38 ms | 44 ms |
| 400 | 278 ms | 421 ms |

## Everyone comes back at once

Until every app is connected and has all it asks for. The app itself waits up to half a second
before it tries. "Thrown out" is how many times the server ended a connection as too slow. We
stopped waiting after 60 seconds.

| People | 2 processors | Thrown out | 1.1 processors | Thrown out |
|---|---|---|---|---|
| 100 | 2.5 s | 0 | 4.6 s | 0 |
| 200 | 4.3 s | 0 | 5.6 s | 0 |
| 260 | **23.8 s** | 781 | 7.8 s | 1 |
| 300 | **17.2 s** | 888 | | |
| 400 | | | 11.7 s | 0 |
| 500 | **not in 60 s** | 6,199 | | |
| 700 | **not in 60 s** | 5,341 | | |

**From 260 it's down to luck.** Earlier runs, made while the tool was being finished and not kept
as files, gave 4.1 s for 260 people and 51 s for 300 on 2 processors, and "not in 60 s" for both 260 and
400 on 1.1. In more than ten runs with 230 people or fewer, nobody was ever thrown out.

**Why.** The server holds at most 256 waiting messages for each app (`GATEWAY_QUEUE`), and throws out
an app with more. An app is in line for news as soon as it connects, but the server only begins to
empty its line once it has read what the app missed. Meanwhile everyone who arrives is
announced to everyone else. With more than about 256 people arriving, the line is full
before it's first emptied. Whoever is thrown out is announced as gone, and then as back, which fills
the others' lines again. The same was seen with 1,000 people on 2026-12-21 ([m0-server.md](m0-server.md)).

**Checked:** with room for 8,192 instead of 256 and nothing else changed, 300 people were back in
5.8 s and 500 in 8.6 s, with nobody thrown out. That shows the cause. It isn't the fix to make: the
limit protects the server's memory.

**Corrected since**, in [#849](https://github.com/EliasHanken/yapp/pull/849): who comes and goes stays
out of an app's line until the app has had its first full list, which holds them anyway. In a build
with that on `fd7be5fa`, on 2 processors, 300 people were back in 3.9 and 6.8 s and 500 in 8.5 and
8.2 s, with nobody thrown out (two runs of each, raw files not kept here). The table above is from
before it.

## Calls and shared screens

LiveKit on the same two processors, with `lk perf load-test` as the people. In each call, 10 people
send sound without a pause, and 10 others each hear 6 of them. A shared screen is 1080p at about 3 Mbit/s.
Nothing was lost in any of them.

| | LiveKit, of 200 % | Out of the machine |
|---|---|---|
| 1 call | 10 % | 2 Mbit/s |
| 4 calls | 36 % | 8 Mbit/s |
| 8 calls | 58 % | 15 Mbit/s |
| 1 share, 10 watch | 6 % | 31 Mbit/s |
| 1 share, 60 watch | 23 % | 164 Mbit/s |
| 4 shares, 40 watch each | 55 % | 455 Mbit/s |

**All of it together:** 200 people as above, 4 calls and a share with 20 watching. Messages took 52 ms
(129 ms on the slower machine), and no sound or picture was lost, also while all 200 came
back at once.

**With shares, the internet line gives way before the processor.** 20 people watching one at 3 Mbit/s is
60 Mbit/s, or 27 GB an hour. The 20 TB a month that ADR-0017 counts on is about 740 such
hours. A share may use up to 6 Mbit/s.

ADR-0017 says to look again at "more than about 30 people active at once". By these numbers the
processors take many more than that.

## What these numbers can't tell

- **It isn't a rented server.** The container ran on a cloud computer with 4 virtual processors (Xeon,
  2.3 GHz), which we may share with others. A rented one also shares its processors, disk and line.
- **How fast a CX23 is, is an estimate.** `stress-ng --crypt 2` gave 4,996 here, and
  [Spare Cores](https://sparecores.com/server/hcloud/cx23) lists 2,704 for the CX23, perhaps with
  another version of the program. That is 54 %, hence 1.1 processors of 2.
- **No real network:** everything was on one computer, with no delay and no loss. Sound was checked for
  loss, not for delay.
- **A new database each time,** with no old messages, files or pictures. #602 had 200,000 old
  messages, on all 4 processors, and took 16 to 18 ms at 10 messages a second.
- **Not included:** signing in with a password, pictures and files, bots, search, cameras, and the
  games' own packages. "Playing" is sitting down and getting up, which is all our server does today.
- **One run of each.** Times vary, most of all when everyone comes back.

## Run it again

```sh
scripts/bench-crowd.sh                          # Linux, with Docker, 4 processors or more
PEOPLE="100 200 260 300 500 700" OUT=docs/benchmarks/raw/cloud-small/full scripts/bench-crowd.sh
PEOPLE="100 200 260 400" BOX_SHARE=1.1 OUT=docs/benchmarks/raw/cloud-small/half scripts/bench-crowd.sh
PEOPLE=100 PACE=10 scripts/bench-crowd.sh       # then PACE=20
```

Raw output: [raw/cloud-small](raw/cloud-small), with versions in `environment.txt`. The server was
`a7c0f84` (0.0.8). For calls and shares, a second LiveKit ran in the container, since our server rightly
throws out anybody without a seat:

```sh
lk perf load-test --room a1 --audio-publishers 10 --subscribers 10 --num-per-second 40 --duration 15s
lk perf load-test --room c1 --video-publishers 1 --no-simulcast --video-codec h264 --subscribers 10 ...
```

`lk` 3.0.2 was changed in two ways that aren't kept here: its sound is nearly silent, so it sent a steady
32 kbit/s, and its pictures were replaced by a moving 1080p test picture.
