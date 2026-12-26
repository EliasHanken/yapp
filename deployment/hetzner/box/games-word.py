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
`main` count: nobody can start one, and a pull request can't pass for one. This server asks for
them, without an account. GitHub knows nothing of this server, and holds no secret of it.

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
from datetime import datetime
from typing import NamedTuple

API = "https://api.github.com/repos/EliasHanken/yapp/actions"
WORKFLOW = "game-window-views.yml"
SYSTEMS = ("macos", "windows")

# How much is enough, and for how long walls count that nobody attacks any more.
ENOUGH, OVER, FRESH = 20, 2 * 86400, 7 * 86400
KEPT = 180 * 86400
# What people have or get next. Dev and Canary only warn: what comes of them can still change.
COUNTS = ("image", "stable", "beta")

NAME = re.compile(
    r"held_walls-(?P<walls>\d{1,4})_(?P<version>\d{1,4}(?:\.\d{1,6}){3})_(?P<clean>\d{1,2})-of-(?P<of>\d{1,2})"
    r"_(?P<view>image|stable|beta|dev|canary)_[a-z0-9.-]{1,40}_try-\d{1,3}")
MOST_AT_ONCE = 10


class Places(NamedTuple):
    # Kept by this program's own user.
    state: pathlib.Path
    # Written by root alone: this program can read it and not change it.
    by_hand: pathlib.Path
    # The folders apps read from. One that isn't there is left out.
    out: list


def read_name(name):
    """What an artifact's name says, or None."""
    found = NAME.fullmatch(name)
    if not found:
        return None
    walls, clean, of = (int(found[part]) for part in ("walls", "clean", "of"))
    if not (0 <= clean <= of and 1 <= of <= MOST_AT_ONCE):
        return None
    return {"walls": walls, "version": found["version"], "clean": clean, "of": of, "view": found["view"]}


def held(results, now, explained=()):
    """For each number of the walls, the web views they have held in."""
    counted = sorted((r for r in results if r["view"] in COUNTS and r["run"] not in explained), key=lambda r: r["at"])
    newest, streaks = {}, {}
    for one in counted:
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


def publish(places, results, now):
    off, explained = said_by_hand(places)
    windows = {} if "windows" in off else held(results, now, explained)
    word = {"v": 1, "made": int(now), "off": off, "windows": windows}
    for folder in places.out:
        if folder.is_dir():
            write(folder / "word.json", word)
    return word


def kept(places):
    try:
        state = json.loads(places.state.read_text())
        return {"runs": list(state["runs"]), "results": list(state["results"])}
    except (OSError, ValueError, KeyError, TypeError):
        return {"runs": [], "results": []}


def look(state, ask, now):
    """Take in the runs that ended since the last time."""
    runs = ask(f"/workflows/{WORKFLOW}/runs?branch=main&event=schedule&status=completed&per_page=100")["workflow_runs"]
    for run in reversed(runs):
        # Asked for above, and looked at again here: these two are what the word rests on.
        if run["event"] != "schedule" or run["head_branch"] != "main":
            continue
        # One that was started again has a new number: what it said before still counts.
        seen = [run["id"], run["run_attempt"]]
        if seen in state["runs"]:
            continue
        known = {one["artifact"] for one in state["results"]}
        for artifact in ask(f"/runs/{int(run['id'])}/artifacts?per_page=100")["artifacts"]:
            read = read_name(artifact["name"])
            if read and artifact["id"] not in known:
                at = int(datetime.fromisoformat(artifact["created_at"].replace("Z", "+00:00")).timestamp())
                state["results"].append({"artifact": artifact["id"], "run": run["id"], "at": at, **read})
        state["runs"].append(seen)
    state["runs"] = state["runs"][-500:]
    state["results"] = [one for one in state["results"] if now - one["at"] <= KEPT]


def turn(places, ask, now):
    state = kept(places)
    # First what is known already, so that "off" waits for nobody.
    word = publish(places, state["results"], now)
    try:
        look(state, ask, now)
    except (OSError, ValueError, KeyError, TypeError) as why:
        print(f"GitHub's answer didn't come or wasn't understood, so nothing new: {why}", file=sys.stderr)
        return word
    write(places.state, state)
    return publish(places, state["results"], now)


def github(path):
    asked = urllib.request.Request(API + path, headers={"Accept": "application/vnd.github+json", "User-Agent": "games-word"})
    with urllib.request.urlopen(asked, timeout=20) as answer:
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
    by_hand(PLACES, what, about)
    # As its own user, like the timer: root writes nothing in a folder of somebody else's.
    subprocess.run(["systemctl", "start", "yapp-games-word.service"], check=True)
    word = json.loads((PLACES.out[0] / "word.json").read_text())
    print(json.dumps(word))
    if what == "off" and about not in word["off"]:
        sys.exit(f"{about} is NOT off: journalctl -u yapp-games-word")


if __name__ == "__main__":
    main()
