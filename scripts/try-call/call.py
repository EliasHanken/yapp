"""A call, as two people have one: heard, muted, a share, leaving and coming back."""
import time

from people import Person
from trial import (KETTLE, both_hear, join, sees, sees_neither, share, sign_in, stop_sharing, switch, watch,
                   whole_everywhere, window)


def steps(trial):
    alice, bob = trial.person("alice", 41), trial.person("bob", 42)
    window(alice, "Red kettle", "#ff0000", 1200, 40)
    window(alice, "Blue kettle", "#0000ff", 1200, 480)

    @trial.step("open and sign in")
    def _():
        for p in trial.people:
            sign_in(p)

    @trial.step("join", ["open and sign in"])
    def _():
        for p in trial.people:
            join(p)
        trial.keep("in-call")

    @trial.step("both heard", ["join"])
    def _():
        return both_hear(alice, bob)

    @trial.step("mute is mute", ["both heard"])
    def _():
        alice.key("ctrl+shift+m")
        time.sleep(1)
        alice.speak(True)
        time.sleep(7)
        muted = bob.hears(5)
        alice.key("ctrl+shift+m")
        time.sleep(7)
        again = bob.hears(5)
        alice.speak(False)
        assert muted < -60 and again > -50, f"muted {muted} dB, then {again} dB"
        return f"muted {muted} dB, unmuted {again} dB"

    @trial.step("a share isn't seen before Watch", ["join"])
    def _():
        share(alice, "Red kettle")
        time.sleep(2)
        sees_neither(bob, 4)
        bob.picture("shared-not-watched")

    @trial.step("Watch", ["a share isn't seen before Watch"])
    def _():
        began = time.time()
        watch(bob)
        now = sees(bob, "red")
        bob.picture("watching")
        return f"{now} after {time.time() - began:.1f} s"

    @trial.step("all of the window is seen: in its tile, large and alone", ["Watch"])
    def _():
        return whole_everywhere(bob, "red", KETTLE)

    @trial.step("Switch, seen without pressing", ["Watch"])
    def _():
        switch(alice, "Blue kettle")
        began = time.time()
        now = sees(bob, "blue")
        took = time.time() - began
        time.sleep(1)
        after = bob.colors()
        bob.picture("switched")
        assert after["red"] < 0.3, f"the first is still there: {after}"
        return f"{now} after {took:.1f} s"

    @trial.step("Stop, and share again at once: not seen before Watch", ["Watch"])
    def _():
        stop_sharing(alice)
        share(alice, "Red kettle")
        time.sleep(1)
        sees_neither(bob, 10)
        watch(bob)
        return sees(bob, "red")

    @trial.step("a whole screen, and both heard meanwhile", ["Watch", "both heard"])
    def _():
        stop_sharing(alice)
        share(alice)
        time.sleep(1)
        watch(bob)
        now = sees(bob, "blue")
        assert now["red"] >= 1.0, f"only one of the two windows: {now}"
        said = both_hear(alice, bob)
        bob.picture("whole-screen")
        stop_sharing(alice)
        return f"{now} | {said}"

    @trial.step("Leave in Settings, and join again", ["both heard"])
    def _():
        alice.key("ctrl+comma")
        time.sleep(2)
        alice.press("Leave voice", last=True)
        time.sleep(3)
        alice.picture("left-in-settings")
        assert not alice.there("Leave voice"), "still in the call"
        assert alice.there("Settings, Profile"), "Settings closed with it"
        alice.key("Escape")
        time.sleep(1)
        join(alice)
        return both_hear(alice, bob)

    @trial.step("the server starts anew during the call", ["both heard"])
    def _():
        alice.speak(True)
        time.sleep(3)
        trial.server.terminate()
        trial.server.wait(30)
        time.sleep(4)
        trial.serve()
        time.sleep(25)
        came = bob.tail(bob.heard_file, 30)
        alice.speak(False)
        tenth = len(came) // 300
        quiet, longest = 0, 0
        for i in range(0, len(came) - tenth, tenth):
            quiet = quiet + 1 if Person.level(came[i:i + tenth]) < -60 else 0
            longest = max(longest, quiet)
        time.sleep(2)
        said = both_hear(alice, bob)
        assert longest < 25, f"a silence of {longest / 10} s | {said}"
        return f"the longest silence in the speech was {longest / 10} s | {said}"

    @trial.step("close the window, open it again, join", ["both heard"])
    def _():
        ended = bob.close()
        assert ended, "closing it leaves YAPP running, and there's no icon by the clock on Linux"
        time.sleep(2)
        bob.open()
        bob.until("lounge", 60)
        bob.picture("opened-again")
        join(bob)
        return both_hear(alice, bob)
