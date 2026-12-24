# A panel that changes every 3 seconds, with 200 people looking

The worst page the server takes: just under 24 KB, changed as often as its limits allow, and open
in 200 apps. Each app does what ours will: it hears `panel.changed`, waits a random 0 to 700 ms
and fetches the page.

| Machine | `mac-m5pro`: Apple M5 Pro (15 cores), 24 GB, macOS 27.0.1 |
|---|---|
| Build | release; rustc 1.100.0; Postgres 18.7 in Docker |
| Data | `seed --profile load --users 1000`; the panel is in `hot`, which all 1,000 can read. 200 of them are connected, and look |
| Page | 23,152 bytes: 3 blocks of 48 rows |
| What | a change every 3 seconds for 60 seconds |
| When | 2026-12-24, with other builds running on the same Mac (load average 6 to 8) |
| Raw output | `raw/mac-m5pro/2026-12-24-load-panel.json`, `raw/mac-m5pro/2026-12-24-load-environment.txt` |

| | median | p95 | max |
|---|---|---|---|
| The bot sends a page → it's answered | 9.2 ms | 12.1 ms | 12.8 ms |
| The bot sends a page → an app is told | 38 ms | 61 ms | 61 ms |
| An app asks for the page → it has it | 3.8 ms | 8.9 ms | 85 ms |
| The bot sends a page → an app has it, its random wait included | 402 ms | 709 ms | 767 ms |

- **The server:** 4.0 % of one core on average, 13.3 % in the busiest second, and 89 MB of memory
  at most. Postgres isn't in these numbers.
- **The network:** 1.5 MB a second for all 200, so about 8 KB a second for each. This is what
  costs most.
- **Nobody missed anything:** 20 changes, 4,000 times told, and all 200 had the last page at the
  end.
- **One change of 21 was refused.** The limit is 20 a minute, so a page every 3 seconds just
  touches it.

What this doesn't say: the apps, the server and Postgres share one computer, with no network
between them. A minute is too short to show memory that grows slowly. And 200 people looking at
one panel isn't 200 people looking at 200.

To run it (it makes a database of its own, and takes it away again):

```sh
SCENARIOS=panel scripts/bench-server.sh
```
