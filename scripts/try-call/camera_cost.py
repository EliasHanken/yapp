"""What the camera in the corner costs in processor time, for the one who reads a channel.

As cost.py: only the differences say something. Jon talks all the time, and he and Ada have
their cameras on until the last part.
"""
import time

from cameras import OTHERS, prepare  # noqa: F401
from cost import compare, finds, reads_nothing_aloud
from in_view import in_corner
from trial import go


def steps(trial):
    found, people = {}, {}
    ready, silent = "Jon talks, with the corner where it should be", "no screen reader is on any more"

    @trial.step(ready)
    def _():
        people["all"] = bob, _, jon = prepare(trial)
        jon.do("speak")
        go(bob, "general")
        said = finds(bob, in_corner(bob, "blue"), found)
        trial.keep("corner")
        return said

    if "all" not in people:
        return
    bob, ada, jon = people["all"]

    @trial.step(silent, [ready])
    def _():
        reads_nothing_aloud(trial)

    def off():
        for one in (ada, jon):
            one.do("camera off")
        time.sleep(4)

    compare(trial, bob, "blue", found, "a channel, no camera on", off, silent, also=lambda: f"; sent: {bob.asks()}")
