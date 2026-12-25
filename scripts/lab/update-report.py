#!/usr/bin/env python3
"""What a practised update did to each person: reads the logs scripts/lab/update.sh left.
Ends with 1 if somebody lost what a release must keep.

usage: update-report.py <folder> <server tag> <app tag>
"""

import sys
from pathlib import Path

folder, server_tag, app_tag = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
NEW = "this checkout"

marks = {}
for line in (folder / "marks").read_text().splitlines():
    at, name = line.split()
    marks[name] = int(at)

# Who, on which app: what happened, in order.
people = {}
for log, app in (("app-old", app_tag), ("app-new", NEW)):
    for line in (folder / f"{log}.log").read_text().splitlines():
        at, _, rest = line.partition(" ")
        if at.isdigit():
            name, _, what = rest.partition(" ")
            people.setdefault(name, (app, []))[1].append((int(at), what))

# Voices are known by their tone.
tones = {what.split()[1]: name for name, (_, events) in people.items()
         for _, what in events if what.startswith("tone ")}
for name, (app, events) in people.items():
    told = [(at, what.split()) for at, what in events]
    people[name] = (app, [
        (at, f"{words[0]} {tones.get(words[1], '?')}" if words[0] in ("heard", "silent")
         else " ".join(words)) for at, words in told])

broken = []


def state(name, word, at):
    """What was last said of `name`'s `word` ("server", "call", "seat", "mic") at that time."""
    said = [what for t, what in people[name][1] if t <= at and what.split()[0] == word]
    return said[-1].partition(" ")[2] if said else ""


def first(name, what, start, end):
    """How long after `start` this happened to `name`, or None."""
    return next((t - start for t, w in people[name][1] if w == what and start <= t <= end), None)


def longest_silence(name, speaker, start, end):
    """How long `name` didn't hear `speaker` at a stretch between `start` and `end`."""
    longest, since = 0, None
    for at, what in people[name][1]:
        if what == f"silent {speaker}" and at <= end:
            since = max(at, start)
        elif what == f"heard {speaker}" and since is not None:
            longest, since = max(longest, min(at, end) - since), None
    return longest if since is None else max(longest, end - since)


def seconds(ms):
    return "-" if ms is None else f"{ms / 1000:.1f} s"


def round_of(n, title, must_stay=()):
    start, end = marks[f"stop{n}"], marks[f"again{n}"]
    in_call = [name for name in people if state(name, "seat", start) == "yes"]
    stays = [name for name in in_call
             if state(name, "seat", end) == "yes" and state(name, "call", end) == "Connected"]
    # Muted by themselves or for everyone, nobody may hear them.
    muted = [name for name in in_call if state(name, "mic", start) == "no"]
    talk = [name for name in stays if name not in muted]
    print(f"\n{title}")
    print(f"The old one stopped in {seconds(marks[f'stopped{n}'] - start)}; "
          f"{seconds(marks[f'up{n}'] - start)} after the stop the other answered.")
    print(f"{'who':<8}{'app':<16}{'back on it':<12}{'the call':<20}"
          f"{'longest silence':<17}{'microphone':<12}joining again")
    for name, (app, events) in sorted(people.items(), key=lambda p: (p[1][0], p[0])):
        back = first(name, "server yes", start, end)
        call, silence = "in none", ""
        if name in stays:
            call = "goes on"
            gaps = [longest_silence(name, other, start, end) for other in talk if other != name]
            silence = f"{max(gaps)} ms" if any(gaps) else "none"
        elif name in in_call:
            out = first(name, "seat no", start, end)
            call = f"out after {seconds(out)}" if out is not None else state(name, "call", end)
        was, now = (state(name, "mic", at) for at in (start, end))
        opened = was == "no" and first(name, "mic yes", start, end) is not None
        again = [w.partition(": ")[2] for t, w in events
                 if w.startswith("joins again") and end <= t <= end + 8_000]
        in_again = state(name, "call", end + 7_000) == "Connected"
        said = "" if not again else "works" if in_again else f"fails: {again[0]}"
        print(f"{name:<8}{app:<16}{seconds(back):<12}{call:<20}{silence:<17}"
              f"{'open' if now == 'yes' else 'closed':<12}{said}")
        if opened:
            broken.append(f"{title}: {name}'s microphone opened by itself")
        if app in must_stay and name in in_call and name not in stays:
            broken.append(f"{title}: {name} fell out of the call")
        if again and not in_again:
            broken.append(f"{title}: {name} couldn't join again")
    heard = {f"{name} heard {other}" for name, (_, events) in people.items() for t, what in events
             for other in muted if what == f"heard {other}" and start <= t <= end + 7_000}
    print("Silence is between those who stayed, told from 250 ms on. Heard though muted:",
          ", ".join(sorted(heard)) or "nobody")
    broken.extend(f"{title}: {what}, who is muted" for what in sorted(heard))


print(f"In one call: people with {app_tag} and with {NEW}'s app.")
print(f"The backup took {seconds(marks['backed-up'] - marks['backup'])}, while they talked.")
round_of(1, f"1. {server_tag} replaced by {NEW}")
round_of(2, f"2. {NEW}, started anew", must_stay=(NEW,))
round_of(3, f"3. Going back to {server_tag}, on the backup")
print()
print((folder / "facts").read_text().rstrip())
print("\nBROKEN:\n" + "\n".join(broken) if broken else "\nNothing a release must keep is broken.")
sys.exit(1 if broken else 0)
