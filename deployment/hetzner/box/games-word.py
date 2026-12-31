#!/usr/bin/env python3
"""The word about web games that every app reads: where the walls round a game have held, and
which systems are turned off (ADR-0021, "When a system gets games").

    sudo box/games-word.py off windows      no games on Windows, at once; stays until "auto"
    sudo box/games-word.py off macos        the same for Macs
    sudo box/games-word.py auto windows     follow the attack runs again
    sudo box/games-word.py explained RUN    leave all of that run out. Only after reading its log:
                                            the trial's own mistake, now mended, or GitHub's
    box/games-word.py show                  what apps read now
    box/games-word.py turn                  what the timer does (yapp-games-word.timer, hourly)

GitHub attacks the game's window every day (.github/workflows/game-window-views.yml) and leaves
how it went in the names of its artifacts, which anybody can list. Only runs on `main` count, by
the clock or started by hand, always with what `main` was then. Every one of them does, so nobody
can start runs until one fits. This server asks for them, without an account.
GitHub knows nothing of this server, and holds no secret of it.

One rule for all that can happen to a run before this server has read it: GitHub numbers them one
by one, and each number has to be accounted for. It's another kind of run, or it's read with a
result for every job that has to leave one. Whatever isn't, because it's gone, was broken off or
never ends, counts as not clean, for every web view. What is read once stays read.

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
API = f"https://api.github.com/repositories/{REPOSITORY}"
WORKFLOW = "game-window-views.yml"
SYSTEMS = ("macos", "windows")

# How many clean ones are enough, and from how many runs: one run is one moment.
ENOUGH, RUNS = 20, 2
# After one that wasn't clean it takes at least this long: or a fault that comes now and then
# would only have to be tried again until twenty fit.
AFTER = 2 * 86400
# For how long walls count that nobody attacks any more.
FRESH = 7 * 86400
KEPT = 180 * 86400
# What people have or get next. Dev and Canary only warn: what comes of them can still change.
COUNTS = ("image", "stable", "beta")

NAME = re.compile(
    r"held_walls-(?P<walls>\d{1,4})_(?P<version>\d{1,4}(?:\.\d{1,6}){3})_(?P<clean>\d{1,2})-of-(?P<of>\d{1,2})"
    r"_(?P<view>image|stable|beta|dev|canary|refused)_(?P<place>[a-z0-9.-]{1,40})_try-\d{1,3}")
# The jobs of a run that have to leave a result, by their names.
JOB = re.compile(r"(?P<view>image|stable|beta) on (?P<place>[a-z0-9.-]{1,40})(?: \([a-z0-9.-]{1,40}\))?")
MOST_AT_ONCE = 10
# GitHub answers a stranger 60 times an hour. A page has 100 runs, and one to read takes two, or
# three if it was started by hand.
ASKED_AT_MOST, PAGES = 50, 20
# Without any results of its own it begins with these.
PAGES_AT_FIRST = 3
# With more than this to read, the results so far are no picture of today.
BEHIND = 3
# A run that takes longer never ends.
LONGEST = 12 * 3600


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
    newest, streaks, unclean = {}, {}, {}
    gone = float("-inf")
    for one in counted:
        if is_gap(one):
            # Nobody knows of which web view or which walls: so of all.
            streaks.clear()
            gone = one["at"]
            continue
        walls, version = one["walls"], int(one["version"].split(".")[0])
        newest[walls] = one["at"]
        if one["clean"] == one["of"]:
            clean, runs, _ = streaks.get((walls, version), (0, frozenset(), 0))
            streaks[walls, version] = (clean + one["of"], runs | {one["run"]}, one["at"])
        else:
            streaks.pop((walls, version), None)
            unclean[walls, version] = one["at"]
    found = {}
    for (walls, version), (clean, runs, last) in sorted(streaks.items()):
        waited = last - max(gone, unclean.get((walls, version), gone)) >= AFTER
        if clean >= ENOUGH and len(runs) >= RUNS and waited and now - newest[walls] <= FRESH:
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
    """What was read so far. `upto`: every run up to this number is accounted for, but those in
    `open`, that weren't there or hadn't ended the last time."""
    try:
        state = json.loads(places.state.read_text())
        return {"upto": int(state["upto"]), "open": {int(n): str(why) for n, why in state["open"].items()},
                "again": {int(run): int(attempt) for run, attempt in state["again"].items()},
                "results": list(state["results"]), "behind": bool(state["behind"])}
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return {"upto": 0, "open": {}, "again": {}, "results": [], "behind": True}


def when(text):
    return int(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp())


def by_a_person(run):
    return run["event"] == "workflow_dispatch"


def is_evidence(run):
    """By the clock, or started by hand on `main`. One of a branch or a pull request says nothing."""
    return run["event"] == "schedule" or by_a_person(run) and run["head_branch"] == "main"


def is_ours(run):
    return (run["head_branch"] == "main" and run["path"] == f".github/workflows/{WORKFLOW}"
            and run["repository"]["id"] == run["head_repository"]["id"] == REPOSITORY)


def is_new(state, run):
    """Whether it was started, or started again, since it was last read."""
    return state["again"].get(run["id"], 0) < run["run_attempt"]


def was_main(run, ask):
    """Whether a run is about what `main` was as it was started. The clock always takes that. By
    hand somebody can start a tag as well, and one named "main" looks just like the branch in
    the list of runs, with any workflow in it. The commit doesn't."""
    newest = ask(f"/commits?sha=refs/heads/main&until={run['created_at']}&per_page=1")
    return [commit["sha"] for commit in newest] == [run["head_sha"]]


def cost(run):
    """How often GitHub is asked for one run."""
    return 3 if by_a_person(run) else 2


def whole(answer, what):
    """All of a list, or None if it's longer than one page."""
    if answer["total_count"] > 100:
        return None
    if answer["total_count"] != len(answer[what]):
        raise ValueError(f"only a part of the {what}")
    return answer[what]


def take_in(state, run, ask):
    """One run that ended: its results, and those that should be there and aren't."""
    if by_a_person(run) and not was_main(run, ask):
        state["again"][run["id"]] = run["run_attempt"]
        return gap(state, run["id"], when(run["updated_at"]), "it isn't about what main was then")
    artifacts = whole(ask(f"/actions/runs/{int(run['id'])}/artifacts?per_page=100"), "artifacts")
    # Every time a job ran, also before the run was started again. One that wasn't started again
    # may be listed twice then, with the same time.
    jobs = whole(ask(f"/actions/runs/{int(run['id'])}/jobs?filter=all&per_page=100"), "jobs")
    state["again"][run["id"]] = run["run_attempt"]
    if artifacts is None or jobs is None:
        return gap(state, run["id"], when(run["updated_at"]), "it was started again too often to read")
    known = {one.get("artifact") for one in state["results"]}
    for artifact in artifacts:
        read = read_name(artifact["name"])
        if read and artifact["id"] not in known:
            state["results"].append({"artifact": artifact["id"], "run": run["id"], "at": when(artifact["created_at"]), **read})
    ran = [job for job in (JOB.fullmatch(name) for name, _ in {(job["name"], job["started_at"]) for job in jobs}) if job]
    due = Counter((job["view"], job["place"]) for job in ran)
    # Where no game opens the run tries that, and says so.
    there = Counter(("image" if one["view"] == "refused" else one["view"], one["place"])
                    for one in state["results"] if one["run"] == run["id"] and not is_gap(one))
    missing = sorted(f"{view} on {place}" for view, place in due - there)
    missing += sorted(set(COUNTS) - {job["view"] for job in ran})
    if missing:
        gap(state, run["id"], when(run["updated_at"]), f"no result of {', '.join(missing)}")


def gap(state, run, at, why):
    """One for each run, at the last time something of it was missing: a run can be started again."""
    before = [one for one in state["results"] if is_gap(one) and one["run"] == run]
    if any(one["at"] >= at for one in before):
        return
    state["results"] = [one for one in state["results"] if one not in before]
    state["results"].append({"run": run, "at": at, "missing": why})
    print(f"run {run} counts as not clean: {why}. Read its log on GitHub, if there is one, before anything else.", file=sys.stderr)


def list_runs(state, ask):
    """The runs by number, as far back as something isn't accounted for. None if that's too far."""
    there, back_to = {}, min([state["upto"] + 1, *state["open"]])
    for page in range(1, (PAGES if state["upto"] else PAGES_AT_FIRST) + 1):
        runs = ask(f"/actions/workflows/{WORKFLOW}/runs?per_page=100&page={page}")["workflow_runs"]
        there.update((run["run_number"], run) for run in runs)
        if len(runs) < 100 or min(there) <= back_to:
            return there, page
    return (None if state["upto"] else there), PAGES


def look(state, ask, now):
    """Account for every run since the last time, the oldest first."""
    there, pages = list_runs(state, ask)
    if there is None:
        state["behind"] = True
        raise ValueError("more runs than can be read")
    if not there:
        return
    # Read already and started again: from then on it has to end, like a new one.
    for number, run in there.items():
        if number <= state["upto"] and is_evidence(run) and is_ours(run) and run["status"] != "completed" and is_new(state, run):
            state["open"].setdefault(number, "runs")
    first = state["upto"] + 1 if state["upto"] else min(there)
    numbers = sorted({*state["open"], *range(first, max(there) + 1)})
    reads = [n for n in numbers if n in there and is_evidence(there[n]) and there[n]["status"] == "completed"]
    state["behind"] = state["behind"] or len(reads) > BEHIND
    may_ask = ASKED_AT_MOST - pages
    for number in numbers:
        run, before = there.get(number), state["open"].get(number)
        why = None
        if run is None:
            # The list can lag, so it has to be gone twice.
            if before in ("gone", "deleted"):
                # One that was seen running went just now, whatever is next to it.
                after = min((n for n in there if n > number), default=None) if before == "gone" else None
                gap(state, number, when(there[after]["updated_at"]) if after else int(now), "the whole run is gone")
            else:
                why = "deleted" if before == "runs" else "gone"
        elif not is_evidence(run):
            pass
        elif not is_ours(run):
            gap(state, run["id"], when(run["updated_at"]), "it isn't one of main's")
        elif run["status"] != "completed":
            why = "runs"
            # This time, if it was started again.
            until = when(run["run_started_at"]) + LONGEST
            if now > until:
                gap(state, run["id"], until, "it doesn't end")
        elif may_ask >= cost(run):
            may_ask -= cost(run)
            take_in(state, run, ask)
        else:
            # The rest the next time, from here on.
            state["behind"] = True
            return
        if why:
            state["open"][number] = why
        else:
            state["open"].pop(number, None)
        state["upto"] = max(state["upto"], number)
    # Started again after it was read, or new under an old number: that only adds to what is known.
    for run in there.values():
        if (is_evidence(run) and is_ours(run) and run["status"] == "completed" and is_new(state, run) and may_ask >= cost(run)):
            may_ask -= cost(run)
            take_in(state, run, ask)
    state["behind"] = False


def turn(places, ask, now):
    state = kept(places)
    # First what is known already, so that "off" waits for nobody.
    publish(places, state, now)
    try:
        look(state, ask, now)
    except (OSError, ValueError, KeyError, TypeError) as why:
        print(f"GitHub's answer didn't come or wasn't understood, so the rest waits: {why}", file=sys.stderr)
    state["again"] = dict(sorted(state["again"].items())[-500:])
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
