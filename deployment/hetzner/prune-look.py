#!/usr/bin/env python3
"""Looks through the archives (`borg list --json` on standard input) before
prune-backups.sh prunes: one a night for the last two weeks and one a week before that, none
twice and none from the future. Says what they are, and what is odd; exits with 1 then.

Borg goes by each archive's own time, which the server that made it chose. So one from the
future, or a second one for a night, can push out a good one."""
import datetime, json, sys

DAILY = 14                                  # as many nights as prune-backups.sh keeps


def odd(archives, now):
    """What looks odd about `archives`, a list of (name, time), in words."""
    said = []
    for name, _ in archives:
        if not name.startswith("yapp-"):
            said.append(f"{name} isn't one of the nightly ones: it would stay for good")
    times = sorted(t for name, t in archives if name.startswith("yapp-"))
    if not times:
        return said + ["there are no backups"]
    for t in times:
        if t > now + datetime.timedelta(hours=1):
            said.append(f"one is from the future: {t:%Y-%m-%d %H:%M}")
    nights = [t.date() for t in times if t <= now + datetime.timedelta(hours=1)]
    for night in sorted({n for n in nights if nights.count(n) > 1}):
        said.append(f"more than one from {night}")
    # A week that has any archive keeps its last one, so two can be 13 days apart.
    recent = now.date() - datetime.timedelta(days=DAILY - 1)
    for before, after in zip(nights, nights[1:] + [now.date()]):
        gap = (after - before).days
        if gap > (1 if after > recent else 13):
            said.append(f"none between {before} and {after}")
    return said


def main():
    archives = [(a["name"], datetime.datetime.fromisoformat(a["time"]))
                for a in json.load(sys.stdin)["archives"]]
    for name, time in archives:
        print(f"  {time:%a %Y-%m-%d %H:%M}  {name}")
    said = odd(archives, datetime.datetime.now())
    for line in said:
        print(f"ODD: {line}")
    if said:
        print("If you can't explain it, don't prune: the server may have been broken into.")
    sys.exit(bool(said))


if __name__ == "__main__":
    main()
