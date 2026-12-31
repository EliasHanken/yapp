"""The camera of whoever talks, in the corner while you read a channel or a Doc.

Bob has the app. Ada and Jon are a program that has a drawn camera each (crates/media-livekit/
examples/on_camera.rs): Ada's is red, Jon's blue, and what Ada shares is green. Whether one of
them talks is up to the steps. In a debug build Bob's own camera is the app's drawn one.
"""
import os
import subprocess
import time

from asked import AT, Asked
from in_view import EDGE, HEADER, HIGH, WIDE, fill, in_corner, messages, middle, nowhere
from people import patch
from trial import PASSWORD, SERVER, SIDEBAR, go, join, sign_in, watch

OTHERS = ("ada", "jon")
COLORS = {"ada": "red", "jon": "blue"}
PICTURE = "The call in lounge,"
SMALL = (WIDE, HIGH)
# The server tells the apps this one.
os.environ["YAPP_MEDIA_URL"] = f"ws://127.0.0.1:{AT}"


class Other:
    """Somebody in the call who does as they're told."""

    def __init__(self, trial, who):
        self.who, self.path = who, trial.out / f"{who}.log"
        with open(self.path, "ab") as log:
            self.proc = subprocess.Popen(
                [trial.program.parent / "on_camera", SERVER, trial.work / "others", "lounge", who, PASSWORD, COLORS[who]],
                stdin=subprocess.PIPE, stdout=log, stderr=log, text=True)
        trial.others.append(self)
        self.done = 0
        self.wait("joined", 60)

    def wait(self, line, seconds=20):
        """Until that's done. When it was, by the clock."""
        end = time.time() + seconds
        while time.time() < end:
            done = [one for one in self.path.read_text(errors="replace").splitlines() if one.endswith(": ok")]
            if len(done) > self.done:
                self.done += 1
                assert f" {self.who} {line}: ok" in done[self.done - 1], done[self.done - 1]
                return int(done[self.done - 1].split()[0]) / 1000
            assert self.proc.poll() is None, f"{self.who} ended: {self.path.read_text(errors='replace')[-400:]}"
            time.sleep(0.05)
        raise RuntimeError(f"{self.who}: {line} isn't done after {seconds} s")

    def do(self, line):
        self.proc.stdin.write(line + "\n")
        self.proc.stdin.flush()
        return self.wait(line)

    def stop(self):
        self.proc.terminate()


def prepare(trial, **also):
    """Bob, Ada and Jon are in the call, and Ada's and Jon's cameras are on."""
    asked = Asked()
    ids = {who: trial.ask(who, "GET", "/v1/account")["user"]["id"] for who in ("bob", *OTHERS)}
    fill(trial)
    trial.ask("alice", "POST", f"/v1/workspaces/{trial.place}/docs", {
        "title": "Kettle plan", "text": "\n\n".join(
            f"## Week {i}\n\nThe kettle is cleaned, and somebody looks after the cups." for i in range(1, 12))})
    bob = trial.person("bob", 42, size=(1500, 880), also=also)
    sign_in(bob)
    go(bob, "general")
    bob.until("Message #general")
    time.sleep(3)
    join(bob)
    ada, jon = (Other(trial, who) for who in OTHERS)
    for one in (ada, jon):
        one.do("camera on")
    names = {ids[who]: who for who in ids}

    def of(cameras):
        return [(names.get(who, who), wide, high) for who, wide, high in cameras]
    bob.asks = lambda: of(asked.now(ids["bob"]))
    bob.asked_since = lambda when: [(at, of(cameras)) for at, cameras in asked.since(ids["bob"], when)]
    return bob, ada, jon


def asks_for(p, *whose, seconds=5):
    """These cameras are sent to them, each at the corner's size, and no others."""
    want = sorted((who, *SMALL) for who in whose)
    end = time.time() + seconds
    while (now := sorted(p.asks())) != want:
        assert time.time() < end, f"{p.who} is sent {now}, not {want}"
        time.sleep(0.2)
    time.sleep(1)
    assert sorted(p.asks()) == want, f"{p.who} is sent {p.asks()} a second later, not {want}"
    return "sent: " + (", ".join(f"{who} {wide}x{high}" for who, wide, high in want) or "no camera")


def at_most_one(p, since):
    """How long more than one camera was sent to them since then, in ms."""
    changes = p.asked_since(since)
    ends = [at for at, _ in changes[1:]] + [time.time()]
    more = sum(end - at for (at, cameras), end in zip(changes, ends) if len(cameras) > 1)
    assert more < 0.5, f"more than one camera for {more:.1f} s: {changes}"
    return f"more than one for {more * 1000:.0f} ms"


def on_page(p, color, seconds=20):
    """Waits until the picture is at the top right of a page that isn't a channel. Where it is."""
    end = time.time() + seconds
    while True:
        _, _, width, height = p.inside()
        at = patch(p.grab(), color, (SIDEBAR, HEADER, width, height))
        if at and at[0] >= width - WIDE - 2 * EDGE and at[3] <= HEADER + HIGH + 2 * EDGE and at[3] - at[1] >= 100:
            return at
        assert time.time() < end, f"{color} isn't at the top right of the page, but: {at}"
        time.sleep(0.5)


def looks(p, seconds):
    """What's in the corner, look by look: (when, color or nothing)."""
    left, top, right, bottom = messages(p)
    end, seen = time.time() + seconds, []
    while time.time() < end:
        px, now = p.grab(), time.time()
        color = next((c for c in ("red", "blue", "green") if patch(px, c, (left, top, right, bottom))), None)
        seen.append((now, color))
        yield seen


def turns(seen):
    """The colours one after another, each once: no two alike beside each other."""
    kept = []
    for _, color in seen:
        if not kept or kept[-1] != color:
            kept.append(color)
    return kept


def steps(trial):
    people = {}

    @trial.step("three in a call, two with their camera on")
    def _():
        people["bob"], people["ada"], people["jon"] = bob, ada, _ = prepare(trial, YAPP_TEST_CAMERA="1")
        ada.do("speak")
        time.sleep(3)
        bob.picture("the-call")
        return f"on the call's page {bob.asks()}"

    if "jon" not in people:
        return
    bob, ada, jon = (people[who] for who in ("bob", "ada", "jon"))
    began = "three in a call, two with their camera on"

    @trial.step("in a channel, the one who talks is in the corner", [began])
    def _():
        go(bob, "general")
        at = in_corner(bob, "red")
        trial.keep("ada-talks")
        assert bob.there(f"{PICTURE} ada's camera"), "it isn't said whose it is"
        return f"{at}; {asks_for(bob, 'ada')}"

    corner = "in a channel, the one who talks is in the corner"

    @trial.step("then another one talks, and it goes to them", [corner])
    def _():
        time.sleep(4)
        ada.do("quiet")
        spoke = jon.do("speak")
        for seen in looks(bob, 12):
            if seen[-1][1] == "blue":
                break
        came = seen[-1][0] - spoke
        bob.picture("jon-talks")
        assert turns(seen) == ["red", "blue"], f"an empty moment, or none: {turns(seen)}"
        assert 1.4 < came < 5, f"it came after {came:.1f} s"
        return f"after {came:.1f} s; {asks_for(bob, 'jon')}; {at_most_one(bob, spoke)}"

    then = "then another one talks, and it goes to them"

    @trial.step("a cough doesn't take it", [then])
    def _():
        jon.do("quiet")
        time.sleep(5)
        ada.do("speak")
        time.sleep(0.6)
        ada.do("quiet")
        for seen in looks(bob, 5):
            pass
        assert turns(seen) == ["blue"], f"it went {turns(seen)}"

    for each in (900, 450):
        @trial.step(f"two talk by turns, {each} ms each: it doesn't jump", [then])
        def _():
            jon.do("speak")
            time.sleep(6)
            began = time.time()
            jon.do(f"turns {each} first")
            ada.do(f"turns {each} second")
            for seen in looks(bob, 12):
                pass
            bob.picture(f"by-turns-{each}")
            sent, changes = asks_for(bob, "jon"), bob.asked_since(began)
            # Once both are quiet it may be Ada's: whoever spoke last stays.
            jon.do("quiet")
            ada.do("quiet")
            assert turns(seen) == ["blue"], f"it went {turns(seen)}"
            assert len(changes) == 1, f"asked for: {changes}"
            return f"{len(seen)} looks in 12 s, all of them Jon's; {sent}"

    @trial.step("in a Doc it's at the top right too", [then])
    def _():
        bob.press("Docs")
        bob.press("Kettle plan")
        time.sleep(1)
        at = on_page(bob, "blue")
        trial.keep("doc")
        return f"{at}; {asks_for(bob, 'jon')}"

    @trial.step("under Settings no camera is sent, and after it one", [then])
    def _():
        go(bob, "general")
        in_corner(bob, "blue")
        bob.key("ctrl+comma")
        bob.until("Settings, Profile")
        under = asks_for(bob)
        bob.picture("settings")
        bob.key("Escape")
        in_corner(bob, "blue")
        return f"{under}; then {asks_for(bob, 'jon')}"

    @trial.step("the shown camera goes off: their face for a moment, then the next", [then])
    def _():
        go(bob, "general")
        in_corner(bob, "blue")
        off = jon.do("camera off")
        gone = face = None
        for seen in looks(bob, 12):
            now, color = seen[-1]
            if gone is None and color != "blue":
                gone = now
                face = bob.there(f"{PICTURE} jon. Back")
                bob.picture("jons-face")
            if color == "red":
                break
        came = seen[-1][0] - off
        bob.picture("then-ada")
        assert turns(seen)[-2:] == [None, "red"], f"it went {turns(seen)}"
        assert face, "Jon's face isn't there in between"
        assert 2.5 < came < 5.5, f"the next came after {came:.1f} s"
        return f"Jon's face after {gone - off:.1f} s, Ada after {came:.1f} s; {asks_for(bob, 'ada')}"

    off = "the shown camera goes off: their face for a moment, then the next"

    @trial.step("only one's own camera is on: no picture", [off])
    def _():
        ada.do("camera off")
        time.sleep(5)
        assert not bob.there(PICTURE), "it's there with no camera on"
        bob.press("Camera")
        # The preview. On this machine it soon says that blurring is too much, and that moves the button.
        bob.until("Turn on camera")
        end = time.time() + 30
        while "camera on" not in bob.log():
            assert time.time() < end, "Bob's camera doesn't come on"
            time.sleep(3)
            if bob.there("Turn on camera"):
                bob.press("Turn on camera")
        ada.do("speak")
        time.sleep(5)
        trial.keep("only-ones-own")
        assert not bob.there(PICTURE), "one's own camera is there"
        said = asks_for(bob)
        ada.do("camera on")
        in_corner(bob, "red")
        bob.picture("own-and-adas")
        said += f"; then with Ada's {asks_for(bob, 'ada')}"
        bob.press("Camera")
        return said

    @trial.step("a share goes first, and a camera comes back after it", [then])
    def _():
        go(bob, "general")
        ada.do("quiet")
        if jon.path.read_text().count("camera on: ok") == jon.path.read_text().count("camera off: ok"):
            jon.do("camera on")
        jon.do("speak")
        in_corner(bob, "blue")
        ada.do("share on")
        time.sleep(3)
        in_corner(bob, "blue")
        unwatched = asks_for(bob, "jon")
        go(bob, "lounge")
        watch(bob)
        time.sleep(3)
        go(bob, "general")
        in_corner(bob, "green")
        nowhere(bob, "blue", 1)
        trial.keep("share-first")
        during = asks_for(bob)
        ended = ada.do("share off")
        for seen in looks(bob, 10):
            if seen[-1][1] == "blue":
                break
        came = seen[-1][0] - ended
        in_corner(bob, "blue")
        bob.picture("camera-again")
        return (f"not watched, {unwatched}; watched, {during}; after it Jon again within {came:.1f} s, "
                f"{asks_for(bob, 'jon')}")

    @trial.step("X puts it away, and no camera is sent", [then])
    def _():
        go(bob, "general")
        jon.do("speak")
        at = in_corner(bob, "blue")
        bob.front()
        bob.point(*middle(at))
        bob.press("Put it away")
        nowhere(bob, "blue")
        bob.picture("put-away")
        return asks_for(bob)

    @trial.step("the search brings it back", ["X puts it away, and no camera is sent"])
    def _():
        go(bob, "show the call's picture")
        at = in_corner(bob, "blue")
        bob.picture("back")
        return f"{at}; {asks_for(bob, 'jon')}"
