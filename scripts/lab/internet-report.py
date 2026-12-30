#!/usr/bin/env python3
"""What bad internet did to each person: reads the logs scripts/lab/internet.sh left. Ends with
1 if somebody muted was heard, or a microphone opened by itself.

usage: internet-report.py <folder>
"""

import statistics
import sys
from pathlib import Path

folder = Path(sys.argv[1])

# What was tried: its name, when it began, when the internet was fine again, when looked until.
tried, titles = [], {0: "Two of four behind the bad internet: kofi, and rosa, who is muted"}
for line in (folder / "marks").read_text().splitlines():
    at, _, what = line.partition(" ")
    if tried and tried[-1][3] is None and what != "over":
        tried[-1][3] = int(at)
    if what == "over":
        tried[-1][2] = int(at)
    elif what.startswith("#"):
        titles[len(tried)] = "The server behind it, so everybody"
    else:
        tried.append([what, int(at), None, None])

# Who: what happened, in order.
people = {}
for log in sorted(folder.glob("app-*.log")):
    for line in log.read_text().splitlines():
        at, _, rest = line.partition(" ")
        if at.isdigit():
            name, _, what = rest.partition(" ")
            people.setdefault(name, []).append((int(at), what))

tones = {what.split()[1]: name for name, events in people.items()
         for _, what in events if what.startswith("tone ")}
for name, events in people.items():
    events.sort()
    people[name] = [(at, f"{what.split()[0]} {tones.get(what.split()[1], '?')}"
                     if what.split()[0] in ("heard", "silent") else what) for at, what in events]
broken = []

# What the app shows for a state of the call, and for being without the server
# (apps/desktop-gpui/src/voice.rs and offline_banner.rs).
SHOWS = {"Reconnecting": "Reconnecting…", "Connecting": "Connecting…", "Idle": "no call",
         "Unavailable": "In voice, no audio", "NoDevices": "Microphone unavailable"}


def state(name, word, at):
    """What was last said of `name`'s `word` ("server", "call", "seat", "mic") at that time."""
    said = [what for t, what in people[name] if t <= at and what.split()[0] == word]
    return said[-1].partition(" ")[2] if said else ""


def silences(name, speaker, start, end):
    """When `name` didn't hear `speaker` between `start` and `end`: from and until."""
    since, found = start if silent_at(name, speaker, start) else None, []
    for at, what in people[name]:
        if start < at <= end:
            if what == f"silent {speaker}":
                since = at
            elif what == f"heard {speaker}" and since is not None:
                found.append((since, at))
                since = None
    return found + ([(since, None)] if since is not None else [])


def silent_at(name, speaker, at):
    said = [what for t, what in people[name]
            if t <= at and what in (f"heard {speaker}", f"silent {speaker}")]
    return not said or said[-1].startswith("silent")


def seconds(ms):
    return f"{ms / 1000:.1f} s"


def shown(name, start, end):
    """What the app showed other than that all is well, and from when until when."""
    told = []
    for word, well, shows in (("call", "Connected", SHOWS.get),
                              ("server", "yes", lambda _: "Can't reach the server"),
                              ("seat", "yes", lambda _: "out of the call")):
        changes = [(start, state(name, word, start))] + [
            (at, what.partition(" ")[2]) for at, what in people[name]
            if start < at <= end and what.split()[0] == word]
        for (at, now), (until, _) in zip(changes, changes[1:] + [(None, None)]):
            if now != well:
                told.append((at, f"{shows(now)} {seconds(at - start)}"
                             f"–{seconds(until - start) if until else 'the end'}"))
    return ", ".join(what for _, what in sorted(told)) or "nothing"


# What a tile says of a connection (apps/desktop-gpui/src/call_delay.rs), and how long it has to
# be worse or better first (call_delay/steady.rs). One who is gone is said to be at once.
SAYS = {"weak": "weak connection", "poor": "poor connection", "gone": "connection lost"}
WORSE = ["fine", "weak", "poor"]
WORSE_FOR, BETTER_FOR = 3_000, 10_000


def told(name, whom, start, end):
    """What `name`'s tile of `whom` said between `start` and `end`: what, from and until."""
    seen = [(at, what.split()[2]) for at, what in people[name] if what.startswith(f"sees {whom} ")]
    begins = max([at for at, _ in seen if at < start - 30_000], default=start - 30_000)
    says, shown, turning, now = [], "fine", None, "fine"
    for at in range(begins, end, 100):
        now = next((now for t, now in reversed(seen) if t <= at), "fine")
        level = "fine" if now == "gone" else now
        side = WORSE.index(level) - WORSE.index(shown)
        if not side:
            turning = None
        elif not turning or (turning[0] > 0) != (side > 0):
            turning = (side, at)
        if turning and at - turning[1] >= (WORSE_FOR if side > 0 else BETTER_FOR):
            shown, turning = level, None
        tile = "gone" if now == "gone" else shown
        if at >= start and (not says or says[-1][0] != tile):
            says.append([tile, at])
    until = [at for _, at in says[1:]] + [None]
    return [(SAYS[tile], at, gone) for (tile, at), gone in zip(says, until) if tile != "fine"]


for n, (what, start, over, end) in enumerate(tried):
    if n in titles:
        print(f"\n## {titles[n]}")
    end = end or max(at for events in people.values() for at, _ in events)
    here = [name for name in people if any(start <= at <= end for at, _ in people[name])]
    muted = [name for name in here if state(name, "mic", start) == "no"]
    print(f"\n{what}: fine again after {seconds(over - start)}, looked at for {seconds(end - start)}")
    print(f"{'who':<8}{'silences':<10}{'longest':<10}{'all heard again':<17}"
          f"{'lost':<8}{'waits':<8}{'round trip':<12}{'quality':<9}the app shows")
    tiles = []
    for name in sorted(here):
        gaps = [gap for other in here if other not in (name, *muted)
                for gap in silences(name, other, start, end)]
        longest = max(((until or end) - since for since, until in gaps), default=0)
        again = "-"
        if gaps:
            last = None if any(until is None for _, until in gaps) else max(u for _, u in gaps)
            again = "never" if last is None else f"after {seconds(last - start)}"
        measured = [w.split()[1:] for at, w in people[name]
                    if w.startswith("measures") and start + 3_000 <= at <= over]
        middle = lambda n: statistics.median(float(m[n]) for m in measured)
        ms = lambda n: f"{middle(n):.0f} ms" if middle(n) >= 0 else "-"
        numbers = ("-", "-", "-", "-")
        if measured:
            words = [m[3] for m in measured]
            numbers = (f"{statistics.mean(float(m[0]) for m in measured):.1f} %",
                       ms(1), ms(2), max(set(words), key=words.count))
        print(f"{name:<8}{len(gaps):<10}{seconds(longest) if gaps else '-':<10}{again:<17}"
              f"{numbers[0]:<8}{numbers[1]:<8}{numbers[2]:<12}{numbers[3]:<9}"
              f"{shown(name, start, end)}")
        if name in muted and any(start <= at <= end and w == "mic yes" for at, w in people[name]):
            broken.append(f"{what}: {name}'s microphone opened by itself")
        for whom in here:
            for says, since, until in told(name, whom, start, end) if whom != name else []:
                tiles.append(f"  {name}'s tile of {whom}: {says} {seconds(since - start)}"
                             f"–{seconds(until - start) if until else 'the end'}")
        for other in muted:
            if any(start <= at <= end and w == f"heard {other}" for at, w in people[name]):
                broken.append(f"{what}: {name} heard {other}, who is muted")
    print("\n".join(["What the tiles said of the others:", *tiles]) if tiles
          else "No tile said anything of a connection.")

print("\nTimes are from when it began. A silence is one of 250 ms or more; what's lost, how long "
      "sound\nwaits in the jitter buffer and the round trip are from while it was bad.")
print("\nBROKEN:\n" + "\n".join(broken) if broken else "\nNobody muted was heard, and no "
      "microphone opened by itself.")
sys.exit(1 if broken else 0)
