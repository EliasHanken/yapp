#!/usr/bin/env python3
"""prune-backups.sh's eyes: reads `borg list --json` on standard input, says what is odd, and
decides which archives go. Nothing the list says is trusted, as the server that made the
archives chose their names and times, and may be somebody else's by now. All times are UTC, as
in the names: prune-backups.sh sets TZ, or they'd move with the summer and with the computer.

  look LEFT PLAN   Shows the archives and what would go, and writes that down in PLAN. LEFT
                   has what the last clearing left. Exits with 3 if something is odd.
  still PLAN all   Before deleting: every archive looked at is there, the same one.
  still PLAN left  Before compacting: every archive meant to stay is, and what was to go went.
  keep PLAN LEFT   Remembers what this clearing leaves, for the next one.
  names PLAN       The names of those that go, a line each.
  written FILE     The repository's transactions file still grows: the newest archive is in it.
  plain            Passes on Borg's own words without anything a terminal would obey.

Any other exit than 0 and 3 means: stop."""
import datetime, json, os, re, sys

DAILY, WEEKLY = 14, 8                       # how many nights stay, and weeks before those
# box/backup-nightly.sh names them; Borg adds the rest to a part, left when one was cut off.
NIGHTLY = re.compile(r"yapp-([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{4})(\.checkpoint(?:\.[0-9]+)?)?")
HOUR = datetime.timedelta(hours=1)          # Borg may wait this long between name and time
ODD = 3


def archives(listed):
    """The repository's id and its archives, oldest first."""
    found = [{"id": a["id"], "name": a["name"], "time": datetime.datetime.fromisoformat(a["time"])}
             for a in listed["archives"]]
    for a in found:
        if not re.fullmatch("[0-9a-f]{64}", a["id"]):
            sys.exit("an archive's id isn't one")
    if len({a["id"] for a in found}) != len(found):
        sys.exit("two archives have the same id, which Borg never does: the server may have been broken into")
    return listed["repository"]["id"], sorted(found, key=lambda a: a["time"])


def shown(a):
    """An archive as a person may read it: `ascii` leaves nothing a terminal would obey."""
    return f"{a['time']:%a %Y-%m-%d %H:%M}  {a['id'][:8]}  {ascii(a['name'][:60])}"


def odd_by_itself(a, now):
    named = NIGHTLY.fullmatch(a["name"])
    if not named:
        return f"not a nightly one, it stays for good: {shown(a)}"
    if a["time"] > now + HOUR:
        return f"from the future: {shown(a)}"
    try:
        apart = abs(a["time"] - datetime.datetime.strptime(named[1], "%Y-%m-%dT%H%M"))
    except ValueError:
        apart = None
    if apart is None or apart > HOUR:
        return f"its time isn't the one in its name: {shown(a)}"
    return None


def same(found):
    """What makes an archive the same one. The time too: Borg's list has it from a place of its
    own, where it can be changed and the id not, and by it we choose what stays."""
    return {(a["id"], a["name"], a["time"]) for a in found}


def nightly(found, now):
    """The whole ones: a part is no night."""
    return [a for a in found if not odd_by_itself(a, now) and not NIGHTLY.fullmatch(a["name"])[2]]


def odd(repository, found, before, now):
    """What looks odd, in words. `before` is what the last clearing left, or None."""
    said = [line for a in found if (line := odd_by_itself(a, now))]
    nights = [a["time"].date() for a in nightly(found, now)]
    if not nights:
        said.append("there are no backups")
    if before is None:
        said.append("nothing on this computer says what the last clearing left, so nobody can "
                    f"tell whether older ones are gone. The oldest is from {nights[0] if nights else 'never'}: "
                    "is that when the backups began?")
    elif before["repository"] != repository:
        said.append("this isn't the repository of the last clearing")
    else:
        said += [f"gone or changed since the last clearing: {shown(a)}" for a in before["left"]
                 if not same([a]) <= same(found)]
        # One made up later, dated back, would push out the real one of its night or week.
        newest = max((a["time"] for a in before["left"]), default=datetime.datetime.min)
        said += [f"it wasn't there at the last clearing, but says it's older: {shown(a)}"
                 for a in nightly(found, now) if a["time"] <= newest
                 and not same([a]) <= same(before["left"]) | same(before["go"])]
    for night in sorted({n for n in nights if nights.count(n) > 1}):
        said.append(f"more than one from {night}")
    # A week that has any archive keeps its last one, so two can be 13 days apart.
    recent = now.date() - datetime.timedelta(days=DAILY - 1)
    for earlier, later in zip(nights, nights[1:] + [now.date()]):
        if (later - earlier).days > (1 if later > recent else 13):
            said.append(f"none between {earlier} and {later}")
    return said


def to_go(found, now):
    """What `borg prune --keep-daily 14 --keep-weekly 8` would take: the last one of each of the
    newest days stays, then the last one of each of the weeks before. Only nightly ones count.
    They go, and the parts from before the newest of them."""
    candidates = nightly(found, now)[::-1]
    stay = set()
    for period, most in (("%Y-%m-%d", DAILY), ("%G-%V", WEEKLY)):
        last, kept = None, 0
        for a in candidates:
            if kept == most:
                break
            if (this := a["time"].strftime(period)) != last:
                last = this
                if a["id"] not in stay:
                    stay.add(a["id"])
                    kept += 1
    return [a for a in found if a["id"] not in stay and not odd_by_itself(a, now)
            and candidates and a["time"] <= candidates[0]["time"]]


def read(path):
    with open(path) as f:
        kept = json.load(f)
    for a in [*kept.get("all", []), *kept.get("go", []), *kept["left"]]:
        a["time"] = datetime.datetime.fromisoformat(a["time"])
    return kept


def write(path, what):
    """All of it or nothing, for its owner alone."""
    fresh = f"{path}.new"
    with open(os.open(fresh, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
        json.dump(what, f, default=lambda time: time.isoformat())
    os.replace(fresh, path)


def look(left_file, plan_file):
    now = datetime.datetime.now()
    repository, found = archives(json.load(sys.stdin))
    said = odd(repository, found, read(left_file) if os.path.exists(left_file) else None, now)
    go = to_go(found, now)
    gone = {a["id"] for a in go}
    for a in found:
        print(f"  {'GOES ' if a['id'] in gone else 'stays'}  {shown(a)}")
    print(f"{len(go)} of {len(found)} would go")
    for line in said:
        print(f"ODD: {line}")
    if any(odd_by_itself(a, now) for a in found):
        print("Such a one stays, and is odd each time. If it has a name of your own, the "
              "README, 7.7, says how to take it away. If not, don't delete it.")
    if said:
        print("If you can't explain it, don't go on: the server may have been broken into, and "
              "this would make final what somebody deleted there.")
    write(plan_file, {"repository": repository, "all": found, "go": go,
                      "left": [a for a in found if a["id"] not in gone]})
    return ODD if said else 0


def still(plan_file, which):
    now = datetime.datetime.now()
    plan = read(plan_file)
    repository, found = archives(json.load(sys.stdin))
    there, known = same(found), same(plan["all"])
    said = [f"gone or changed: {shown(a)}" for a in plan[which] if not same([a]) <= there]
    if repository != plan["repository"]:
        said.append("another repository")
    if which == "left":
        said += [f"it didn't go: {shown(a)}" for a in plan["go"] if same([a]) <= there]
    # Tonight's may have come meanwhile.
    said += [line for a in found if not same([a]) <= known and (line := odd_by_itself(a, now))]
    for line in said:
        print(f"CHANGED MEANWHILE: {line}")
    return 1 if said else 0


def written(path):
    now = datetime.datetime.now()
    _, found = archives(json.load(sys.stdin))
    with open(path, errors="replace") as f:
        line = re.fullmatch(r"transaction [0-9]+, UTC time (\S+)", (f.read().splitlines() or [""])[-1])
    try:
        last = datetime.datetime.fromisoformat(line[1])
        if max(a["time"] for a in nightly(found, now)) - HOUR <= last <= now + HOUR:
            return 0
        print(f"the last line of the transactions file is from {last}, not from the newest archive")
    except (TypeError, ValueError):
        print("the last line of the transactions file, or the newest archive, has no time")
    return 1


def plain():
    while words := os.read(0, 65536):
        os.write(1, bytes(b for b in words if b in b"\t\n" or 32 <= b < 127))
    return 0


def main(what, *args):
    if what == "look":
        return look(*args)
    if what == "still":
        return still(*args)
    if what == "keep":
        plan = read(args[0])
        # An odd one isn't missed when somebody removes it. What was to go may still be
        # there if this stops half-way.
        write(args[1], {"repository": plan["repository"], "go": plan["go"],
                        "left": nightly(plan["left"], datetime.datetime.now())})
        return 0
    if what == "names":
        for a in read(args[0])["go"]:
            print(a["name"])
        return 0
    if what == "written":
        return written(*args)
    if what == "plain":
        return plain()
    sys.exit(__doc__)


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:] or [""]))
