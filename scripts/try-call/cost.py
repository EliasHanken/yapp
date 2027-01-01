"""What the picture in the corner costs in processor time, for the one who watches.

The numbers are only worth something beside each other: this machine has no graphics card, so
what a card would draw is drawn by the processor. That part is given by itself.
"""
import json
import time

import numpy as np

from in_view import in_corner, messages, middle, prepare
from people import patch
from trial import go

SECONDS, ROUNDS = 60, 2
# A window with writing that runs by, 1280 wide: a share that stands still costs nearly nothing.
MOVING = ("Moving kettle", "#ff0000", 1200, 40, 213, 56,
          "i=0; while sleep 0.04; do i=$((i+1)); echo \"$i: the kettle in the kitchen sings, and $((i*7919%1000)) cups are ready\"; done")
CALL, CORNER, AWAY, ALONE = "the call's page", "a channel, with the corner", "a channel, after X", "a channel, nothing shared"


def measure(p):
    time.sleep(5)
    began, (all_before, drawn_before) = time.monotonic(), p.used()
    time.sleep(SECONDS)
    took, (all_after, drawn_after) = time.monotonic() - began, p.used()
    whole, drawing = (100 * x / took for x in (all_after - all_before, drawn_after - drawn_before))
    return {"all": round(whole, 1), "drawing": round(drawing, 1), "rest": round(whole - drawing, 1)}


def moves(p, within):
    """How many of 10 looks at that part, a third of a second apart, are new."""
    left, top, right, bottom = within
    looks = []
    for _ in range(11):
        looks.append(p.grab()[top:bottom, left:right])
        time.sleep(0.3)
    return sum(not np.array_equal(a, b) for a, b in zip(looks, looks[1:]))


def reads_nothing_aloud(trial):
    """With a screen reader on, the whole window is drawn for each picture, and there are two a second."""
    for p in trial.people:
        p.read_aloud(False)
    time.sleep(3)
    for p in trial.people:
        assert "Accessibility deactivated" in p.log(), f"{p.who}'s app doesn't say so"


def finds(bob, at, found):
    """Keeps where things are for later, when nothing has a name."""
    bob.front()
    bob.point(*middle(at))
    x, y, w, h = bob.place("Put it away")
    found.update(corner=at, x=(x + w // 2, y + h // 2), messages=messages(bob))
    return f"{at}, X at {found['x']}"


def compare(trial, bob, color, found, alone, stop, needs, also=lambda: ""):
    """Measures the call's page, the corner and after X by turns, and at the end after `stop`, as `alone`."""
    counts = {}

    def count(where):
        counts.setdefault(where, []).append(now := measure(bob))
        bob.picture("cost-" + where.replace("'", "").replace(",", "").replace(" ", "-") + f"-{len(counts[where])}")
        return f"{now}{also()}"

    # Nothing has a name now: the keys, and places that were found before.
    for turn in range(1, ROUNDS + 1):
        @trial.step(f"{turn}: {CALL}", [needs])
        def _():
            go(bob, "lounge")
            assert bob.colors()[color] > 5, "it isn't large"
            return count(CALL)

        @trial.step(f"{turn}: {CORNER}", [needs])
        def _():
            go(bob, "general")
            bob.point(found["messages"][0] + 200, 400)
            time.sleep(1)
            assert bob.colors()[color] > 1, "it isn't in the corner"
            new = moves(bob, found["corner"])
            assert new >= 8, f"the picture stands still: {new} of 10 looks were new"
            return count(CORNER)

        @trial.step(f"{turn}: {AWAY}", [f"{turn}: {CORNER}"])
        def _():
            bob.point(*middle(found["corner"]))
            bob.click(*found["x"])
            bob.point(found["messages"][0] + 200, 400)
            time.sleep(1)
            assert patch(bob.grab(), color, found["messages"]) is None, "it's still in the corner"
            now = count(AWAY)
            go(bob, "show the call's picture")
            return now

    @trial.step(alone, [needs])
    def _():
        stop()
        time.sleep(5)
        assert max(bob.colors().values()) < 0.3, "it's still there"
        return count(alone)

    lines = [f"Processor time of Bob's app, in % of one processor, {SECONDS} s each:"]
    for where, some in counts.items():
        lines.append(f"  {where}: " + "; ".join(
            f"{one['all']} (drawing in software {one['drawing']}, the rest {one['rest']})" for one in some))
    print("\n".join(lines), flush=True)
    (trial.out / "cost.txt").write_text("\n".join(lines) + "\n")
    (trial.out / "cost.json").write_text(json.dumps(counts, indent=1))


def steps(trial):
    found = {}

    @trial.step("Bob watches a share that moves, with the corner where it should be")
    def _():
        _, bob = prepare(trial, [MOVING])
        go(bob, "general")
        said = finds(bob, in_corner(bob, "red"), found)
        trial.keep("corner")
        return said

    if len(trial.people) < 2:
        return
    alice, bob = trial.people
    silent = "no screen reader is on any more"

    @trial.step(silent, ["Bob watches a share that moves, with the corner where it should be"])
    def _():
        reads_nothing_aloud(trial)

    compare(trial, bob, "red", found, ALONE, lambda: alice.key("ctrl+shift+s"), silent)
