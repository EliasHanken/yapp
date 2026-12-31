"""The screen you watch, in the corner of the messages while you read a channel."""
import time

import numpy as np

from people import patch
from trial import KETTLE, all_of_it, go, join, share, sign_in, switch, watch, whole_everywhere, window

HEADER = 44
# Its size, and how far from the messages' edges, with its rim.
WIDE, HIGH, EDGE, RIM = 320, 180, 16, 4


def messages(p):
    """Where the messages are: over the message box, under the channel's name."""
    x, y, width, _ = p.place("Message composer")
    return x, HEADER, x + width, y


def in_corner(p, color, seconds=20):
    """Waits until the picture is in the corner, and only there. Where it is."""
    end = time.time() + seconds
    while True:
        left, top, right, bottom = messages(p)
        _, _, width, height = p.inside()
        px = p.grab()
        # Everything beside the sidebar: over the message box or the details it would count.
        at = patch(px, color, (left - 16, HEADER, width, height))
        if at and at[0] >= right - WIDE - EDGE - RIM and at[2] <= right + EDGE \
                and at[1] >= top and at[3] <= top + EDGE + HIGH + RIM and at[3] - at[1] >= 100:
            assert at[3] <= bottom, f"it lies over the message box, which begins at {bottom}: {at}"
            return at
        assert time.time() < end, f"{color} isn't in the corner of {(left, top, right, bottom)}, but: {at}"
        time.sleep(0.5)


def nowhere(p, color, seconds=3):
    """It isn't over the page for that long."""
    end = time.time() + seconds
    while time.time() < end:
        left, _, _, _ = messages(p)
        _, _, width, height = p.inside()
        at = patch(p.grab(), color, (left - 16, HEADER, width, height))
        assert at is None, f"{color} is still there: {at}"
        time.sleep(0.4)


def middle(at):
    return (at[0] + at[2]) // 2, (at[1] + at[3]) // 2


def fill(trial, count=24):
    for i in range(1, count + 1):
        trial.write("alice", "general", f"Kettle report {i}\n" + "\n".join(
            f"{line}. Pot {i * line} is warm, and the lid of {i + line} rattles." for line in range(1, 6)))


def prepare(trial, windows):
    """Bob watches what Alice shares, and has read #general before."""
    fill(trial)
    alice = trial.person("alice", 41, screen=(2600, 950))
    # Wide enough for the corner beside the details.
    bob = trial.person("bob", 42, size=(1500, 880))
    for one in windows:
        window(alice, *one)
    for p in trial.people:
        sign_in(p)
    go(bob, "general")
    bob.until("Message #general")
    time.sleep(3)
    for p in trial.people:
        join(p)
    share(alice, windows[0][0])
    time.sleep(1)
    watch(bob)
    return alice, bob


def steps(trial):
    @trial.step("Bob watches")
    def _():
        _, bob = prepare(trial, [("Red kettle", "#ff0000", 1200, 40), ("Blue kettle", "#0000ff", 1200, 480)])
        time.sleep(4)
        trial.keep("watching")
        now = bob.colors()
        assert now["red"] > 5, f"it isn't large: {now}"
        return now

    if len(trial.people) < 2:
        return
    alice, bob = trial.people

    @trial.step("all of the window is seen: in its tile, large and alone", ["Bob watches"])
    def _():
        return whole_everywhere(bob, "red", KETTLE)

    @trial.step("in a channel it's in the corner of the messages, off the message box", ["Bob watches"])
    def _():
        go(bob, "general")
        at = in_corner(bob, "red")
        trial.keep("corner")
        return f"{at}, the messages: {messages(bob)}"

    corner = "in a channel it's in the corner of the messages, off the message box"

    @trial.step("all of the window is seen in the corner", [corner])
    def _():
        return all_of_it(bob, "red", KETTLE)

    @trial.step("it stays while the messages scroll", [corner])
    def _():
        left, top, right, bottom = messages(bob)
        beside = (slice(top + 60, bottom - 20), slice(left, right - WIDE - 2 * EDGE))
        said = []
        for name, (x, y) in (("beside it", (left + 200, (top + bottom) // 2)), ("on it", middle(in_corner(bob, "red")))):
            before, was = bob.grab()[beside], in_corner(bob, "red")
            bob.scroll(x, y, 8)
            changed = (np.abs(bob.grab()[beside] - before).max(-1) > 40).mean()
            now = in_corner(bob, "red")
            assert changed > 0.01, f"the wheel {name} didn't scroll: {changed:.2%} changed"
            assert now == was, f"it moved from {was} to {now}"
            said.append(f"the wheel {name}: {changed:.1%} of the messages' pixels changed")
        bob.picture("scrolled")
        bob.scroll(left + 200, (top + bottom) // 2, -30)
        return "; ".join(said)

    @trial.step("Switch shows in the corner, without pressing", [corner])
    def _():
        switch(alice, "Blue kettle")
        began = time.time()
        at = in_corner(bob, "blue")
        took = time.time() - began
        nowhere(bob, "red", 1)
        bob.picture("switched")
        switch(alice, "Red kettle")
        in_corner(bob, "red")
        return f"{at} after {took:.1f} s"

    @trial.step("X puts it away", [corner])
    def _():
        bob.front()
        bob.point(*middle(in_corner(bob, "red")))
        bob.picture("pointer-on-it")
        bob.press("Put it away")
        nowhere(bob, "red")
        trial.keep("put-away")
        assert bob.there("Leave voice"), "it left the call"

    @trial.step("it stays away after a look at the call", ["X puts it away"])
    def _():
        go(bob, "lounge")
        go(bob, "general")
        time.sleep(1)
        nowhere(bob, "red")

    @trial.step("the search brings it back", ["X puts it away"])
    def _():
        go(bob, "show the call's picture")
        at = in_corner(bob, "red")
        bob.picture("back")
        return at

    @trial.step("a click on it goes to the call", ["the search brings it back"])
    def _():
        bob.front()
        bob.click(*middle(in_corner(bob, "red")))
        bob.until("Fold the call away", 10)
        time.sleep(2)
        now = bob.colors()
        trial.keep("back-in-the-call")
        assert now["red"] > 5, f"it isn't large: {now}"
        return now
