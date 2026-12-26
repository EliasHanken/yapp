#!/usr/bin/env python3
"""The word about web games that every app reads: where the walls round a game have held, and
which systems are turned off (ADR-0021, "When a system gets games").

    sudo box/games-word.py off windows      no games on Windows, at once; stays until "auto"
    sudo box/games-word.py off macos        the same for Macs
    sudo box/games-word.py auto windows     follow the attack runs again
    sudo box/games-word.py explained RUN    that run's failure was the trial's own, and is mended
    box/games-word.py show                  what apps read now
    box/games-word.py turn                  what the timer does (yapp-games-word.timer, hourly)

GitHub attacks the game's window every day (.github/workflows/game-window-views.yml) and leaves
how it went in the names of its artifacts, which anybody can list. Only runs by the clock on
`main` count, always with what `main` was then; starting one again adds a result and takes none
away. A result that is missing counts as one that isn't clean. This server asks for them, without
an account. GitHub knows nothing of this server, and holds no secret of it.

What's published can only take games away. The app itself has which systems can have them.
"""

import json
import os
import pathlib
import re
import subprocess
import sys
import time
import urllib.request
from collections import Counter
from datetime import datetime
from typing import NamedTuple

# By its number: a name can be given to another repository.
REPOSITORY = 1494488421
API = f"https://api.github.com/repositories/{REPOSITORY}/actions"
WORKFLOW = "game-window-views.yml"
SYSTEMS = ("macos", "windows")

# How much is enough, and for how long walls count that nobody attacks any more.
ENOUGH, OVER, FRESH = 20, 2 * 86400, 7 * 86400
KEPT = 180 * 86400
# What people have or get next. Dev and Canary only warn: what comes of them can still change.
COUNTS = ("image", "stable", "beta")

NAME = re.compile(
    r"held_walls-(?P<walls>\d{1,4})_(?P<version>\d{1,4}(?:\.\d{1,6}){3})_(?P<clean>\d{1,2})-of-(?P<of>\d{1,2})"
    r"_(?P<view>image|stable|beta|dev|canary|refused)_(?P<place>[a-z0-9.-]{1,40})_try-\d{1,3}")
# The jobs of a run that have to leave a result, by their names.
JOB = re.compile(r"(?P<view>image|stable|beta) on (?P<place>[a-z0-9.-]{1,40})(?: \([a-z0-9.-]{1,40}\))?")
MOST_AT_ONCE = 10
# How many runs are read in one turn: GitHub answers a stranger 60 times an hour.
RUNS_AT_ONCE = 25
# With more than this to read, the results so far are no picture of today.
BEHIND = 3


class Places(NamedTuple):
    # Kept by this program's own user.
    state: pathlib.Path
    # Written by root alone: this program can read it and not change it.
    by_hand: pathlib.Path
    # The folders apps read from, each in that of an address. Not every address is there.
    out: list


def read_name(name):
    """What an artifact's name says, or None."""
    found = NAME.fullmatch(name)
    if not found:
        return None
    walls, clean, of = (int(found[part]) for part in ("walls", "clean", "of"))
    if not (0 <= clean <= of and 1 <= of <= MOST_AT_ONCE):
        return None
    return {"walls": walls, "version": found["version"], "clean": clean, "of": of, "view": found["view"], "place": found["place"]}


def is_gap(one):
    """A result that should be there and isn't."""
    return "missing" in one


def held(results, now, explained=()):
    """For each number of the walls, the web views they have held in."""
    counted = sorted((r for r in results if (is_gap(r) or r["view"] in COUNTS) and r["run"] not in explained), key=lambda r: r["at"])
    newest, streaks = {}, {}
    for one in counted:
        if is_gap(one):
            # Nobody knows of which web view or which walls: so of all.
            streaks.clear()
            continue
        walls, version = one["walls"], int(one["version"].split(".")[0])
        newest[walls] = one["at"]
        clean, since, _ = streaks.get((walls, version), (0, one["at"], 0))
        if one["clean"] == one["of"]:
            streaks[walls, version] = (clean + one["of"], since if clean else one["at"], one["at"])
        else:
            streaks[walls, version] = (0, one["at"], one["at"])
    found = {}
    for (walls, version), (clean, since, last) in sorted(streaks.items()):
        if clean >= ENOUGH and last - since >= OVER and now - newest[walls] <= FRESH:
            found.setdefault(str(walls), []).append(version)
    return found


def said_by_hand(places):
    """(systems that are off, runs that are explained). What can't be read turns all off."""
    try:
        said = json.loads(places.by_hand.read_text())
    except FileNotFoundError:
        return [], []
    except (OSError, ValueError):
        return list(SYSTEMS), []
    off, explained = (said.get("off", []), said.get("explained", [])) if isinstance(said, dict) else (None, None)
    if not isinstance(off, list) or not isinstance(explained, list) or any(system not in SYSTEMS for system in off):
        return list(SYSTEMS), []
    return sorted(set(off)), explained


def by_hand(places, what, about):
    off, explained = said_by_hand(places)
    if what == "off":
        off = [*off, about]
    elif what == "auto":
        off = [system for system in off if system != about]
    else:
        explained = [*explained, int(about)]
    write(places.by_hand, {"off": sorted(set(off)), "explained": sorted(set(explained))})


def write(file, content):
    """Whole or not at all."""
    new = file.with_name(f".{file.name}.new")
    new.write_text(json.dumps(content) + "\n")
    new.chmod(0o644)
    new.replace(file)


def publish(places, state, now):
    off, explained = said_by_hand(places)
    windows = {} if "windows" in off or state["behind"] else held(state["results"], now, explained)
    word = {"v": 1, "made": int(now), "off": off, "windows": windows}
    for folder in places.out:
        if folder.is_dir():
            write(folder / "word.json", word)
    return word


def not_said(places, what, about, since):
    """The addresses that are there and don't say what was just asked for, with a new word."""
    silent = []
    for folder in places.out:
        if not folder.parent.is_dir():
            continue
        try:
            word = json.loads((folder / "word.json").read_text())
            right = word["made"] >= int(since) and (what == "explained" or (about in word["off"]) == (what == "off"))
        except (OSError, ValueError, KeyError, TypeError):
            right = False
        if not right:
            silent.append(folder)
    return silent


def kept(places):
    try:
        state = json.loads(places.state.read_text())
        return {"runs": list(state["runs"]), "results": list(state["results"]), "absent": list(state["absent"]),
                "behind": bool(state["behind"])}
    except (OSError, ValueError, KeyError, TypeError):
        return {"runs": [], "results": [], "absent": [], "behind": True}


def when(text):
    return int(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp())


def counts(run):
    """Whether what this run says counts. All of it was asked for, and is looked at again here:
    these are what the word rests on."""
    return (run["event"] == "schedule" and run["head_branch"] == "main" and run["status"] == "completed"
            and run["path"] == f".github/workflows/{WORKFLOW}"
            and run["repository"]["id"] == run["head_repository"]["id"] == REPOSITORY)


def whole(answer, what):
    """All of a list, or nothing: a part of it could lack what matters."""
    if answer["total_count"] != len(answer[what]):
        raise ValueError(f"only a part of the {what}")
    return answer[what]


def take_in(state, run, ask):
    """One run: its results, and those that should be there and aren't."""
    known = {one.get("artifact") for one in state["results"]}
    for artifact in whole(ask(f"/runs/{int(run['id'])}/artifacts?per_page=100"), "artifacts"):
        read = read_name(artifact["name"])
        if read and artifact["id"] not in known:
            state["results"].append({"artifact": artifact["id"], "run": run["id"], "at": when(artifact["created_at"]), **read})
    # Every time a job ran, also before the run was started again. One that wasn't started again
    # may be listed twice then, with the same time.
    jobs = {(job["name"], job["started_at"]) for job in whole(ask(f"/runs/{int(run['id'])}/jobs?filter=all&per_page=100"), "jobs")}
    ran = [job for job in (JOB.fullmatch(name) for name, _ in jobs) if job]
    due = Counter((job["view"], job["place"]) for job in ran)
    # Where no game opens the run tries that, and says so.
    there = Counter(("image" if one["view"] == "refused" else one["view"], one["place"])
                    for one in state["results"] if one["run"] == run["id"] and not is_gap(one))
    missing = sorted(f"{view} on {place}" for view, place in due - there)
    missing += sorted(set(COUNTS) - {job["view"] for job in ran})
    if missing:
        gap(state, run["id"], when(run["updated_at"]), missing)


def look(state, ask):
    """Take in the runs that ended since the last time, the oldest first."""
    runs = ask(f"/workflows/{WORKFLOW}/runs?per_page=100")["workflow_runs"]
    find_the_gone(state, runs)
    # One that was started again has a new number: what it said before still counts.
    new = [run for run in reversed(runs) if counts(run) and [run["id"], run["run_attempt"]] not in state["runs"]]
    state["behind"] = state["behind"] or len(new) > BEHIND
    for run in new[:RUNS_AT_ONCE]:
        take_in(state, run, ask)
        state["runs"].append([run["id"], run["run_attempt"]])
    state["behind"] = len(new) > RUNS_AT_ONCE


def gap(state, run, at, missing):
    state["results"].append({"run": run, "at": at, "missing": missing})
    print(f"run {run} counts as not clean, as this is missing: {', '.join(missing)}. If GitHub lost it: explained {run}", file=sys.stderr)


def find_the_gone(state, runs):
    """GitHub numbers a workflow's runs one by one. A number that isn't there was a run that
    somebody took away. The list can lag, so it has to be gone twice."""
    there = {run["run_number"]: run for run in runs}
    gone = set(range(min(there), max(there))) - set(there) if there else set()
    known = {one["run"] for one in state["results"] if is_gap(one)}
    for number in sorted(gone & set(state["absent"]) - known):
        after = min(other for other in there if other > number)
        gap(state, number, when(there[after]["updated_at"]), ["the whole run"])
    state["absent"] = sorted(gone)


def turn(places, ask, now):
    state = kept(places)
    # First what is known already, so that "off" waits for nobody.
    word = publish(places, state, now)
    try:
        look(state, ask)
    except (OSError, ValueError, KeyError, TypeError) as why:
        print(f"GitHub's answer didn't come or wasn't understood, so the rest waits: {why}", file=sys.stderr)
    state["runs"] = state["runs"][-500:]
    state["results"] = [one for one in state["results"] if now - one["at"] <= KEPT]
    write(places.state, state)
    return publish(places, state, now)


class Stay(urllib.request.HTTPRedirectHandler):
    """Whoever sends this elsewhere isn't followed: that's an error."""

    def redirect_request(self, *_):
        return None


def github(path, api=API):
    asked = urllib.request.Request(api + path, headers={"Accept": "application/vnd.github+json", "User-Agent": "games-word"})
    with urllib.request.build_opener(Stay).open(asked, timeout=20) as answer:
        return json.loads(answer.read(8 << 20))


PLACES = Places(
    state=pathlib.Path("/var/lib/yapp-games/results.json"),
    by_hand=pathlib.Path("/etc/yapp/games-by-hand.json"),
    out=[pathlib.Path("/srv/yapp-updates/games"), pathlib.Path("/srv/yapp-updates-domain/games")])


def main():
    os.umask(0o022)
    what, *about = sys.argv[1:] or [""]
    if what == "turn" and not about:
        print(json.dumps(turn(PLACES, github, time.time())))
        lacks = [str(folder) for folder in PLACES.out if folder.parent.is_dir() and not folder.is_dir()]
        if lacks:
            sys.exit(f"no word at {', '.join(lacks)}: run box/setup-games.sh")
    elif what == "show" and not about:
        print((PLACES.out[0] / "word.json").read_text(), end="")
    elif what in ("off", "auto") and len(about) == 1 and about[0] in SYSTEMS:
        now_by_hand(what, about[0])
    elif what == "explained" and len(about) == 1 and about[0].isdigit():
        now_by_hand(what, about[0])
    else:
        sys.exit(__doc__)


def now_by_hand(what, about):
    if os.geteuid() != 0:
        sys.exit("run as root (sudo)")
    began = time.time()
    by_hand(PLACES, what, about)
    # As its own user, like the timer: root writes nothing in a folder of somebody else's.
    # The timer may have it running already, from before this: then once more.
    for _ in range(3):
        subprocess.run(["systemctl", "start", "yapp-games-word.service"], check=False)
        silent = not_said(PLACES, what, about, began)
        if not silent:
            break
    if silent:
        sys.exit("NOT said at " + ", ".join(map(str, silent)) + "\n"
                 "A folder that isn't there: box/setup-games.sh makes it, then run this again.\n"
                 "Anything else: journalctl -u yapp-games-word")
    print((PLACES.out[0] / "word.json").read_text(), end="")


if __name__ == "__main__":
    main()
