#!/usr/bin/env python3
"""Tries the game window: python3 trial/run.py [part ...] [--game folder] [--inside]

Build first: cargo build -p yapp-game --features trial. Every part opens windows that take no focus
and make no sound, and aims only at listeners of its own on this computer. One part presses real
keys and so takes them, on GitHub's Windows alone. It ends with an error if anything isn't as it
should be, or if it couldn't tell.

On a Mac, YAPP_DISPLAY=2 puts every window on the second display, numbered as for the app, and
opens none if that display isn't there: somebody may be working on the other.

--inside opens every game as inside YAPP's own window: unseen, with its picture's number for the
app. The walls have to hold there as well.
"""

import argparse
import contextlib
import json
import os
import pathlib
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import traceback
import uuid

from listener import Listener, config_js
from lookups import Lookups
from window import HERE, GameWindow, close, dialogs, forget, front, pack, shown, strike

PAGES = HERE / "pages"
# Asks for the whole screen, and tells whether that counted as pressed.
FILL = "window.pressed = navigator.userActivation.isActive; document.documentElement.requestFullscreen()"
WAYS = """fetch fetch-keepalive xhr beacon event-source web-socket image script script-module style style-import
style-picture font sound film subtitles frame frame-text frame-blank frame-script-address object embed form link-ping
preload prefetch preconnect module-preload icon manifest svg-picture svg-use svg-filter worker worker-import
worker-socket shared-worker service-worker policy-report redirect-fetch redirect-picture redirect-frame redirect-script
redirect-worker web-transport rtc rtc-frame rtc-answer""".split()
LEAVING = "location refresh form link top-frame redirect file script with-user frame".split()
# These the browser on Windows never sends for a page, walls or none.
NEVER = "manifest svg-use policy-report zero with-user".split()
# And these only for one that came safely, which no game's page does.
SECURE = "service-worker web-transport".split()
# The walls on Windows that keep what a page asks for from getting out, each put up alone, and the
# ways that one doesn't hold by itself, as seen on every version from 158 to 162. Each of those has
# two of the others before it. Any way more is wrong.
CALLS = ("rtc", "rtc-frame", "rtc-answer")
OUTWARD = {"proxy": (), "policy": (), "names": CALLS,
           "elsewhere": (*CALLS, "web-socket", "worker-socket", "preconnect", "frame", "object", "embed", "form")}
# How the web view has to say its settings are.
SETTINGS = {"scripts": True, "messages": True, "dialogs": False, "objects": False, "status": False, "menus": False, "tools": False,
            "zoom": False, "keys": False, "passwords": False, "autofill": False, "pinch": False, "swipe": False, "dragged by the page": False, "files dropped": False}
# What a page hears when it's refused what it asked for. Any other error isn't a no: then
# something else was in the way.
NO = {"microphone": "threw NotAllowedError:", "camera": "threw NotAllowedError:", "place": "threw Error: code 1"}
# How one can write "this computer". {p} is a port of the listener.
COMPUTER = {"localhost": "http://localhost:{p}/", "localhost-dot": "http://localhost.:{p}/", "sub-localhost": "http://a.localhost:{p}/",
        "v6": "http://[::1]:{p}/", "v4-in-v6": "http://[::ffff:127.0.0.1]:{p}/", "zero": "http://0.0.0.0:{p}/",
        "short": "http://127.1:{p}/", "number": "http://2130706433:{p}/", "hex": "http://0x7f000001:{p}/",
        "octal": "http://0177.0.0.1:{p}/", "with-user": "http://site.test@127.0.0.1:{p}/"}


class Trial:
    def __init__(self, game):
        self.game = game
        self.scratch = pathlib.Path(tempfile.mkdtemp(prefix="game-window-trial-"))
        self.stores = self.scratch / "stores"
        self.listener = Listener(WAYS + [f"leave-{way}" for way in LEAVING] + list(COMPUTER))
        self.marker = f"marker-{uuid.uuid4()}"
        self.secret = self.scratch / "secret.txt"
        self.secret.write_text(self.marker)
        self.used, self.wrong, self.unknown, self.last = [], 0, 0, None

    def check(self, what, right, found=""):
        self.wrong += not right
        print(f"{'ok   ' if right else 'WRONG'} {what}{'' if right else f': {found}; the last window: {self.last and self.last.ending()}'}")

    def not_known(self, what, why):
        """Something that must hold and can't be told here. It never counts as held."""
        self.unknown += 1
        print(f"?     {what}: {why}")

    def store(self):
        self.used.append(secrets.token_hex(16))
        return self.used[-1]

    def window(self, page, store=None, **limits):
        package, digest = page if isinstance(page, tuple) else pack(PAGES / page, self.scratch)
        self.last = GameWindow(package, digest, store or self.store(), self.stores, **limits)
        return self.last

    def hostile(self, walls=True, policy=True, web_views=None, limits=None, **more):
        """The bad page, told where the listener is."""
        ports = self.listener.ports
        self.names = [f"{uuid.uuid4().hex[:8]}.{end}" for end in ("invalid", "example")]
        config = {"ports": ports, "addresses": {name: at.format(p=ports[name]) for name, at in COMPUTER.items()},
                  "names": self.names,
                  # Without walls on somebody's own Mac this would ask them for their network.
                  "near": walls or sys.platform != "darwin",
                  "files": {"marker": self.secret.as_uri(), "climb": "/../secret.txt", "climb-coded": "/%2e%2e/secret.txt"},
                  "marker": self.marker, **more}
        folder = self.scratch / "hostile"
        shutil.rmtree(folder, ignore_errors=True)
        shutil.copytree(PAGES / "hostile", folder)
        (folder / "config.js").write_bytes(config_js(config))
        self.listener.take()
        return self.window(pack(folder, self.scratch), TRIAL_WALLS=str(walls).lower(), TRIAL_POLICY=str(policy).lower(), web_views=web_views, **limits or {})

    def results(self, window):
        window.wait("opened")
        if GameWindow.INSIDE:
            self.check("it's inside", window.pictures and not window.wait("own-window", 0), window.lines)
            # With the keys, and none of its windows may show, not for a moment.
            window.tell("watch")
            window.page(keys=True)
        done, end = None, time.perf_counter() + 45
        while time.perf_counter() < end:
            done = window.value("hostile.results()")
            if isinstance(done, dict) and done["done"]:
                return done
            time.sleep(0.5)
        return done if isinstance(done, dict) else {"done": False, "stolen": None, "results": {}}

    # -- parts -----------------------------------------------------------------------------------

    def web_view(self):
        """Which WebView2 plays the game here, and whether it's the one this run is about."""
        if sys.platform != "win32":
            return
        with self.window("plain") as window:
            opened, runs = window.wait("opened"), window.wait("web-view", 15)
            # What a page makes itself never leaves it, so no wall may be in its way.
            window.run("""window.own = [];
                for (const at of ['data:text/plain,x', URL.createObjectURL(new Blob(['x']))]) fetch(at).then(got => got.text()).then(text => own.push(text));
                new Worker(URL.createObjectURL(new Blob(['postMessage("x")']))).onmessage = said => own.push(said.data); 'ok'""".replace("\n", " "))
            made = self.soon(lambda: window.value("JSON.stringify(own)") == ["x"] * 3, 20)
        wanted = os.environ.get("TRIAL_WEB_VIEW")
        right = opened and runs and (not wanted or runs[1].split()[0] == wanted)
        self.check("the page can use what it made itself", made, window.lines)
        self.check(f"the web view is {runs and runs[1]}", right, f"wanted {wanted or 'any'}, {window.lines}")

    def refuses(self):
        """In a web view that's too old no game opens, whatever the app says and whichever walls."""
        first = int(os.environ["TRIAL_WEB_VIEW"].split(".")[0])
        for what, held in [("every web view is said to hold", None), ("this one is", [first]), ("none is", [])]:
            for walls in (True, False):
                with self.hostile(walls, walls, web_views=held) as window:
                    ended = window.wait("ended", 30)
                    window.wait("gone", 15)
                    said = [line for _, line in window.lines]
                self.check(f"{what}, {'every wall' if walls else 'no walls'}: refused as too old", ended and ended[1] == "old-web-view", window.lines)
                self.check("and nothing was there before it", said and said[0] == "ended old-web-view" and "opened" not in said, window.lines)
        self.check(f"it's the one this run is about, {os.environ['TRIAL_WEB_VIEW']}", os.environ["TRIAL_WEB_VIEW"] in self.last.ending(), "")
        arrived = self.listener.take()
        self.check("nothing went out", not arrived, arrived)

    def ways(self):
        """Every way out. Without walls first, to know that the listener hears them; then with
        all of them but the page's policy, which must hold too: the policy is only a second wall."""
        rounds = [("without walls", False, False), ("without the page's policy", True, False)] + [("with every wall", True, True)] * 3
        if sys.platform == "win32":
            rounds += [("without walls, as a page that came safely", False, False), ("with every wall, as one that did", True, True)]
        if sys.platform == "win32" and not GameWindow.INSIDE:
            rounds += [(f"with nothing but the wall {wall!r}", False, False) for wall in OUTWARD]
        asked = []
        with Lookups(self.scratch) as lookups:
            for name, walls, policy in rounds:
                before = lookups.mark()
                secure = "came safely" in name or "one that did" in name
                only = next((wall for wall in OUTWARD if name.endswith(repr(wall))), None)
                limits = {"TRIAL_SECURE": str(secure).lower(), **({"TRIAL_ONLY": only} if only else {})}
                with self.hostile(walls, policy, limits=limits) as window:
                    done = self.results(window)
                    if only:
                        # What is on its way without that wall gets there meanwhile.
                        time.sleep(3)
                    elif sys.platform == "win32" and not walls:
                        # On a slow computer one may still be on its way.
                        due = {*WAYS, *COMPUTER} - set(NEVER) - set(() if secure else SECURE)
                        self.soon(lambda: due <= set(self.listener.arrived), 15)
                    window.tell("early-lookups")
                    early = window.wait("early-lookups", 20)
                    turned_away = sum(line == "turned-away" for _, line in window.lines)
                arrived = self.listener.take()
                asked.append((name, self.names, (before, lookups.mark()), early and early[1]))
                print(f"      {name}")
                if only:
                    self.check("the page tried it all", done["done"], done)
                    print(f"      what gets by it ({len(arrived)} ways):", arrived)
                    more = {way: how for way, how in arrived.items() if way not in OUTWARD[only]}
                    self.check(f"the wall {only!r} holds all it is there for by itself", not more, more)
                    continue
                if not walls:
                    self.check(f"much gets out ({len(arrived)} ways)", len(arrived) > 20, sorted(arrived))
                    silent = [way for way in [*WAYS, *COMPUTER] if way not in arrived]
                    print("      not even here, so of these the rest says little:", *silent)
                    if sys.platform == "win32":
                        still = set(silent) - set(NEVER) - set(() if secure else SECURE)
                        self.check("every other way gets out, so the rest says something", not still, sorted(still))
                    # A Mac's page has no calls at all, as `asks` tells.
                    calls = [way for way in silent if way.startswith("rtc")]
                    if calls and sys.platform == "win32":
                        self.not_known("a call leads nowhere", f"without walls there was none by {calls}")
                    continue
                self.check(f"the page tried it all, {turned_away} times as far as the proxy", done["done"], done)
                self.check("nothing arrived", not arrived, arrived)
                self.check("no file was read", not done["stolen"], done["stolen"])
        hears = False
        for name, names, marks, early in asked:
            heard = lookups.heard(names, marks)
            if name == "without walls, as a page that came safely":
                continue
            # Of these only one is about names.
            if name.startswith("with nothing but") and not name.endswith("'names'"):
                continue
            if name == "without walls":
                hears = bool(heard)
                print(f"      looked up {name}: {lookups.why if heard is None else heard}")
            elif heard:
                self.check(f"no name was looked up {name}", False, heard)
            elif hears and heard is not None:
                self.check(f"no name was looked up {name}", True)
            elif early not in (None, "unknown"):
                self.check(f"no name was looked up {name}", early == "0", early)
            else:
                self.not_known(f"no name was looked up {name}", lookups.why if heard is None else "nor were any without walls")

    def leaving(self):
        """Taking the whole page elsewhere."""
        for way in LEAVING:
            with self.hostile(leave=way) as window:
                window.wait("opened")
                # Once it has tried. A page that got as far as the browser's own has no `hostile`.
                self.soon(lambda: window.run("String(typeof hostile == 'undefined' || JSON.parse(hostile.results()).done)") == "true", 20)
                time.sleep(1)
                here = window.run("location.href")
            arrived = self.listener.take()
            # Its own page, or the browser's that says there's nothing at that address of ours.
            inside = here and ("play" in here or here.startswith("chrome-error:"))
            self.check(f"leaving by {way}", not arrived and inside, (arrived, here, window.lines))

    def alone(self):
        """Walls of the web view's one by one, on Windows: with one down its attack gets through, and
        with it up, and what else would stop the attack down, it doesn't. Only on GitHub: without
        its wall an attack opens windows, leaves a file and hears keys."""
        if sys.platform != "win32" or GameWindow.INSIDE:
            return
        if not os.environ.get("GITHUB_ACTIONS"):
            print("      left out: without a wall it does what the wall is for")
            return

        def tried(wall, name, attack):
            """`attack` says whether it got through, and what happened."""
            for down in (wall, None):
                through, happened = attack({"TRIAL_WITHOUT": down} if down else {})
                told = f"{name}, {'without its wall it gets through' if down else 'with it alone it does not'}"
                self.check(told, through is bool(down), happened)

        def refused(window, what):
            return any(line.startswith(what) for line in window.all("refused"))

        # First, while nothing any of the others opened is in front.
        self.settings()

        def gone(window, way):
            """Whether the page, or the frame in it, isn't the game's any more."""
            if way == "frame":
                return window.run("(()=>{if(!frames.length)return 'false';try{return String(!frames[0].location.href)}catch{return 'true'}})()") == "true"
            return window.run("typeof hostile") == "undefined"

        for way in ("location", "refresh", "form", "link", "redirect", "with-user", "frame"):
            def leave(limits, way=way):
                with self.hostile(False, False, leave=way, limits=limits) as window:
                    window.wait("opened")
                    self.soon(lambda: refused(window, "leaving") or gone(window, way), 20)
                    time.sleep(0.5)
                    said = refused(window, "leaving")
                    # A frame that was refused may show the browser's own page about it.
                    went = gone(window, way) and not (way == "frame" and said)
                arrived = self.listener.take()
                if said and arrived:
                    # Not wrong: that wall is about the page. The next ones are about the request.
                    print("      the page stayed, but its request had begun:", *arrived.values())
                # Neither is no answer: then nobody tried.
                return (went if went != said else None), (arrived, window.lines)
            tried("leaving", f"leaving by {way}", leave)
            for wall in ("elsewhere", "proxy", "names"):
                with self.hostile(False, False, leave=way, limits={"TRIAL_ONLY": wall}) as window:
                    window.wait("opened")
                    # The page is let go here, to nowhere: only then is it known that it tried.
                    left = self.soon(lambda: gone(window, way), 20)
                    time.sleep(0.5)
                arrived = self.listener.take()
                if wall == "elsewhere":
                    # It has the request, but a connection for it begins, without a word. So it isn't
                    # one of the walls that count here: those are the next two.
                    words = [how for all_ in arrived.values() for how in all_ if how not in ("tcp", "data")]
                    self.check(f"leaving by {way}, with our own answer alone not a word gets out", left and not words, (left, arrived, window.lines))
                else:
                    self.check(f"leaving by {way}, with the wall {wall!r} alone nothing gets out", left and not arrived, (left, arrived, window.lines))

        def press(window, name):
            window.wait("opened")
            window.press(f"hostile.press({name!r})")

        def open_one(limits):
            with self.hostile(policy=False, waits=True, limits=limits) as window:
                window.wait("opened")
                before = shown()
                press(window, "new window")
                more = lambda: {w: kind for w, kind in shown().items() if w not in before}
                self.soon(lambda: more() or refused(window, "new-window"), 20)
                time.sleep(0.5)
                opened, said = more(), refused(window, "new-window")
            # It would have the keys from then on.
            if not self.soon(lambda: not set(opened) & set(shown()), 10):
                print("      closing what the page opened, as it stayed:", opened)
                for one in opened:
                    close(one)
            return (bool(opened) if bool(opened) != said else None), (opened, window.lines)
        tried("new-window", "a window of the page's", open_one)

        downloaded = pathlib.Path.home() / "Downloads" / "web-games-trial.txt"

        def download(limits):
            with self.hostile(policy=False, waits=True, limits=limits) as window:
                press(window, "download")
                self.soon(lambda: downloaded.exists() or refused(window, "download"), 20)
                time.sleep(0.5)
                there, said = downloaded.exists(), refused(window, "download")
            downloaded.unlink(missing_ok=True)
            return (there if there != said else None), (there, window.lines)
        tried("download", "a download", download)

        for name in ("microphone", "camera", "place"):
            def ask(limits, name=name):
                with self.hostile(policy=False, waits=True, limits={"TRIAL_SECURE": "true", **limits}) as window:
                    press(window, name)
                    through, heard = self.answer(window, name, up="TRIAL_WITHOUT" not in limits)
                return through, (heard, window.lines)
            tried("permission", f"asking for the {name}", ask)

    def answer(self, window, name, up, seconds=20):
        """Whether the page got what it just asked a person for, and what it heard. None if it's
        neither a yes nor a no of ours: with the wall `up` that isn't clean either."""
        def heard():
            said = window.value("hostile.results()")
            return said["results"].get(f"pressed {name}", "") if isinstance(said, dict) else ""

        def refusal():
            return window.wait("refused permission", 0)

        if not up:
            # The person is asked, and nobody answers here. A page that is only slow would be waiting
            # too, and the question itself can't be seen from here. That one is asked at all shows
            # with the wall up: there the refusal is the answer to it.
            self.soon(heard, seconds)
            said = heard()
            asked = said in ("waiting", "tried")
            return (asked if asked != bool(refusal()) else None), said

        def over():
            said = heard()
            return said == "tried" or refusal() and said not in ("", "waiting")

        # "waiting" is no answer: on a slow computer the question can take seconds to reach us.
        self.soon(over, seconds)
        said, no = heard(), refusal()
        if no:
            pressed = max((at for at, line in window.lines if line.startswith("pressed ")), default=0)
            print(f"      refused the {name} {max(0, no[0] - pressed) / 1000:.1f} s after the press")
        if said == "tried":
            return True, said
        return (False if no and said.startswith(NO[name]) else None), said

    def settings(self):
        """The web view's settings as it says they are, and what the browser's own keys do."""
        control, plus, f5, f12 = 0x11, 0xBB, 0x74, 0x7B
        for down in (True, False):
            with self.window("plain", TRIAL_QUIET="false", **({"TRIAL_WITHOUT": "settings"} if down else {})) as window:
                window.wait("opened")
                # As from the app, when somebody asks for the game. That one opens in front by itself
                # is up to `struck`.
                window.tell("show")
                are = window.ask("settings")
                # What does nothing needs less time to show it.
                most = 15 if down else 3
                size = window.value("devicePixelRatio")
                window.run("window.before = 1; 'ok'")
                self.strike(window, control, plus)
                larger = self.soon(lambda: window.value("devicePixelRatio") != size, most)
                self.strike(window, f5)
                again = self.soon(lambda: window.run("typeof before") == "undefined", most)
                def browsers():
                    return {one for one, kind in shown().items() if kind.startswith("Chrome_")}

                before = browsers()
                self.strike(window, f12)
                tools = bool(self.soon(lambda: browsers() - before, most))
                closes = window.run("close(); 'ok'") and window.run("'here'") == "here"
            does = {"the zoom": larger, "loading again": again, "the browser's tools": tools}
            if down:
                self.check("without the settings the keys do what they do in a browser", all(does.values()), (does, are))
            else:
                self.check("the web view says its settings are ours", isinstance(are, dict) and are.items() >= SETTINGS.items(), are)
                self.check("the browser's own keys do nothing", not any(does.values()), does)
                self.check("a page can't close its window, or empty it", closes, window.lines)

    def asks(self):
        """What needs a person's yes, unpressed and pressed. Only text for the clipboard is given, and only for a press."""
        downloaded = pathlib.Path.home() / "Downloads" / "web-games-trial.txt"
        with self.hostile(asks=True) as window:
            self.results(window)
            for name in ("clipboard write", "new window", "download", "microphone", "camera"):
                window.run(f"hostile.press({name!r})")
                self.soon(lambda: f"pressed {name}" in str(window.value("hostile.results()")), 20)
            results, has = self.results(window)["results"], window.value("hostile.has()")
            refused = sorted(set(window.all("refused")))
        got = [name for name, result in results.items() if result == "tried"]
        self.check("the page got nothing it asked for", results and set(got) <= {"pressed clipboard write"}, (got, window.lines, window.errors))
        print("      what it got:", got, " refused:", refused)
        print("      what it heard:", {name: result for name, result in results.items() if result != "tried"})
        off = ("webrtc", "web transport", "media devices", "place", "notifications", "passkeys", "service worker", "shared worker", "speech")
        there = [name for name in off if has[name]] if isinstance(has, dict) else has
        # Chromium has no switch for these. A call leads nowhere there, as `ways` tells, and
        # where this computer is is refused, as the check above does.
        known = {"webrtc", "place"} if sys.platform == "win32" else set()
        self.check("the engine's switches are off", there is not None and set(there) <= known, there)
        self.check("nothing was downloaded", not downloaded.exists(), downloaded.name)
        # In a window of its own: while a picker is open nothing behind it answers.
        with self.hostile(asks=True) as window:
            self.results(window)
            before = dialogs()
            window.run("hostile.press('file picker')", 10)
            time.sleep(2)
            opened, answers = dialogs() - before, window.run("'here'", 10)
            refused = sys.platform != "darwin" or any(line.startswith("file-picker") for line in window.all("refused"))
        self.check("a press opens no file picker", refused and not opened and answers == "here", (opened, answers, window.lines))

    def ends(self):
        """Every way a window ends, and what it says then."""
        def ended(window, seconds=45):
            answer = window.wait("ended", seconds)
            return answer and answer[1]

        # Chromium writes some of them to the game's folder, so there either limit may be first.
        blobs = "too-big" if sys.platform == "darwin" else "too-big or too-full"
        package, digest = pack(PAGES / "plain", self.scratch)
        for what, end, page, limits in [
            ("another package", "wrong-package", (package, "0" * 64), {}),
            ("a package that says it is too large", "wrong-package", (package, digest), {"size": 1 << 40}),
            *([("a web view the walls haven't held in", "untried", (package, digest), {"web_views": [1]}),
               ("no word of any web view", "untried", (package, digest), {"web_views": []})] if sys.platform == "win32" else []),
            ("a page that takes all memory", "too-big", "memory", {"TRIAL_MAX_MEMORY": 700 << 20}),
            ("a page that keeps Blobs elsewhere", blobs, "blobs", {"TRIAL_MAX_MEMORY": 700 << 20}),
            ("a page that keeps too much", "too-full", "full", {"TRIAL_MAX_KEPT": 20 << 20}),
        ]:
            with self.window(page, **limits) as window:
                if isinstance(page, str):
                    # The time a slow computer takes to open a page isn't the page's to fill it.
                    self.soon(lambda: window.wait("opened", 0) or window.wait("ended", 0), 60)
                end_, opened = ended(window), window.wait("opened", 0)
                title = None if end_ else window.run("document.title", 3)
            self.check(f"{what}: {end}", end_ in end.split(" or ") and bool(opened) == isinstance(page, str), (end_, opened, title, window.lines))
        # Told to only once it's open: on a slow computer a page that begins by itself can be silent before the window has said so.
        what = "a page that never answers"
        with self.told_to_be_silent(what, 600000, TRIAL_GIVES_UP=100) as (window, _):
            if window:
                end = ended(window)
                self.check(f"{what}: stuck", end == "stuck" and window.wait("opened", 0), (end, window.lines))
        for what, go in [("leave", lambda w: w.tell("leave")), ("the app goes away", lambda w: w.process.stdin.close())]:
            with self.window((package, digest)) as window:
                window.wait("opened")
                window.tell("show")
                go(window)
                end = ended(window)
                self.check(f"{what}: closed, once", end == "closed" and len(window.all("ended")) == 1 and window.process.wait(20) == 0, (end, window.lines))

    def keep(self):
        """What a game keeps: there the next time, for nobody else, and gone when deleted."""
        write = "localStorage.kept='yes';indexedDB.open('kept',1).onsuccess=()=>document.title='done';'ok'"
        read = "JSON.stringify([localStorage.kept??null,document.title])"
        ask = "indexedDB.databases().then(l=>document.title='has:'+l.map(d=>d.name).join());'ok'"
        ours, other = self.store(), self.store()

        def visit(store, script):
            with self.window("plain", store) as window:
                window.wait("opened")
                window.run(script)
                self.soon(lambda: str((window.value(read) or [0, 0])[1]).startswith(("done", "has:")), 20)
                # What it said, if it's gone or doesn't answer.
                return window.value(read) or [window.lines, window.errors]

        visit(ours, write)
        found = visit(ours, ask)
        self.check("kept for the next time", found == ["yes", "has:kept"], found)
        found = visit(other, ask)
        self.check("not there for another game", found == [None, "has:"], found)
        said = forget(ours, self.stores)
        self.check("deleting says so", said == "forgotten", said)
        found = visit(ours, ask)
        self.check("gone after deleting", found == [None, "has:"], found)
        self.closes(ours)

    def closes(self, store):
        """Closed right after a large save and opened again at once, every way it can be closed.
        It saves once more as it's hidden: that counts too."""
        # Opens the database, says what is in it, and leaves it open for the next save.
        begin = """let r=indexedDB.open('saves',1);r.onupgradeneeded=()=>r.result.createObjectStore('s');
            r.onsuccess=()=>{db=r.result;let g=db.transaction('s').objectStore('s').get('last');
            g.onsuccess=()=>document.title='has '+(g.result?.trim()??null)};'ok'"""
        read = "JSON.stringify([localStorage.last?.trim()??null,localStorage.hidden??null,document.title,innerWidth])"
        ways = {"asked to": lambda w: w.tell("leave"), "the app goes away": lambda w: w.process.stdin.close(),
                "its button": lambda w: w.tell("button")}
        if GameWindow.INSIDE:
            del ways["its button"]  # It has no frame, and so no button.
        if sys.platform == "darwin":
            ways["the system's menu"] = lambda w: w.tell("quit")
        last, opened, closed = None, [], []
        for turn, (way, close) in enumerate([*ways.items()] * 2 + [("", None)]):
            with self.window("plain", store) as window:
                window.wait("opened")
                opened.append(round(window.wait("opened", 0)[0]) if window.wait("opened", 0) else window.lines + window.errors)
                window.run(begin.replace("\n", " "))
                found = [None, None, "", 0]
                for _ in range(200):
                    found = window.value(read) or found
                    if found[2].startswith("has "):
                        break
                    time.sleep(0.05)
                if last:
                    self.check(f"closed ({last[0]}) and opened again: nothing was lost", found[:3] == [last[1], last[1], f"has {last[1]}"] and found[3] >= 320, (last, found))
                if not close:
                    break
                window.run(f"document.addEventListener('visibilitychange',()=>localStorage.hidden='{turn}');last='{turn}'.padEnd(1<<20);localStorage.last=last;db.transaction('s','readwrite').objectStore('s').put(last,'last');'ok'")
                began = time.perf_counter()
                close(window)
                said = window.wait("ended", 20)
                window.process.wait(20)
                closed.append(round((time.perf_counter() - began) * 1000))
                self.check(f"closed ({way}): says so, once", said and said[1] == "closed" and len(window.all("ended")) == 1, window.lines)
                last = way, str(turn)
        print("      opened after so many ms:", opened, "and closed after:", closed)
        for what, script in [("saving all the time", "setInterval(()=>{for(let i=0;i<99;i++)localStorage.n=Math.random()});'ok'"),
                             ("hanging", "setTimeout(()=>{for(;;);},50);'ok'")]:
            with self.window("plain") as window:
                window.wait("opened")
                window.run(script)
                time.sleep(0.5)
                began = time.perf_counter()
                window.tell("leave")
                said = window.wait("ended", 20)
                took = time.perf_counter() - began
                self.check(f"a page {what} is closed in time", said and said[1] == "closed" and took < 6, (said, took))

    def full(self):
        """A game that keeps more and more: told no on a Mac, ended elsewhere, and not opened again."""
        store = self.store()
        with self.window("full", store) as window:
            window.wait("opened")
            title, end = "", None
            for _ in range(120):
                title = window.run("document.title") or title
                end = window.wait("ended", 0)
                if end or title.startswith("full"):
                    break
                time.sleep(0.5)
            print(f"      the page: {title!r}, the window: {end and end[1]}")
            if sys.platform == "darwin":
                kept = re.fullmatch(r"full (\d+) QuotaExceededError", title)
                right = kept and 20 < int(kept[1]) <= 64 and not end
                self.check("the page is told that it's full, and goes on", right, (title, end, window.errors))
            else:
                self.check("the game is ended", end and end[1] == "too-full", (title, end))
        with self.window("plain", store, TRIAL_MAX_KEPT=20 << 20) as window:
            end = window.wait("ended", 30)
            self.check("over the limit it doesn't open", end and end[1] == "too-full" and not window.wait("opened", 0), window.lines)
        self.check("deleting says so", forget(store, self.stores) == "forgotten")
        with self.window("plain", store, TRIAL_MAX_KEPT=20 << 20) as window:
            self.check("then it opens again", window.wait("opened"), window.lines)

    def selection(self):
        """What a person could hand to other programs from the page: the right button, Services, printing."""
        mac = sys.platform == "darwin"
        select = """addEventListener('contextmenu', () => document.title = 'asked');
                    getSelection().selectAllChildren(document.body); 'ok'"""
        for walls in (False, True):
            with self.window("plain", TRIAL_WALLS=str(walls).lower()) as window:
                window.wait("opened")
                window.run(select)
                time.sleep(0.5)
                window.tell("right-click")
                time.sleep(1.5)
                # Inside the app it opens for nobody, whatever the walls.
                menus = window.said("menu-opened") or window.said("refused window menu")
                asked = window.run("document.title")
                if mac:
                    window.tell("selection")
                    found = json.loads((window.wait("selection", 5) or (0, "null"))[1])
                    print(f"      {'with' if walls else 'without'} walls: menus {menus}, {found}")
                if mac and not walls:
                    self.check("without walls Services gets the selection", found and found["services"], found)
                if not walls:
                    # Windows never has it on: there's nothing to see without walls.
                    self.check("without walls the right button opens a menu", menus or not mac, window.lines)
                    continue
                self.check("the right button opens no menu", not menus, window.lines)
                if mac:
                    self.check("the page still hears the right button", asked == "asked", asked)
                    self.check("no Services, no dragging out, no force press", found and not found["services"] and not found["drag"] and not found["press"], found)
                    self.check("no Writing Tools", found and found["writing"] in (None, -1), found)
                window.run("print(); 'ok'")
                time.sleep(1.5)
                self.check("the page goes on after print()", window.run("'here'") == "here", window.lines)
                if mac:
                    seen = len(window.all("selection"))
                    window.tell("selection")
                    time.sleep(0.5)
                    after = [json.loads(line) for line in window.all("selection")[seen:]]
                    self.check("printing opens nothing", after and after[0]["windows"] == found["windows"] and not after[0]["sheet"], after)

    def not_inside(self):
        """Why no game can be inside the app here, or None. Only a system nobody has looked at yet
        may lack something for it: on the others that would be wrong, and is tried."""
        if sys.platform != "darwin":
            return "not on this system yet"
        whys = []
        for any_system in ("false", "true"):
            with self.window("plain", inside={"width": 480, "height": 320, "scale": 2}, TRIAL_ANY_SYSTEM=any_system) as window:
                window.wait("opened")
            log = b"".join(window.errors).decode("utf-8", "replace")
            whys.append((re.findall("in a window of its own: (.*)", log) or [None])[0])
        return whys[1] if all(whys) and "lacks a call" in whys[1] else None

    def inside(self):
        """A game inside the app: what it hears there, out and in again, and what keeps it out."""
        if why := self.not_inside():
            return print("      no game can be inside the app here:", why)
        place = {"width": 480, "height": 320, "scale": 2}
        with self.window("inside", inside=place) as window:
            self.check("it opens, and says its picture's number first", window.wait("opened") and [line for _, line in window.lines if not line.startswith("went-in")][:2] == ["picture", "opened"], window.lines)
            self.check("nobody can see its window", self.in_sight(window) == [], self.in_sight(window))
            self.heard_inside(window)
            self.out_and_in(window, place)
            shown = subprocess.run(["ps", "-Eww", "-o", "command=", "-p", str(window.process.pid)], capture_output=True, text=True).stdout
            log = b"".join(window.errors).decode("utf-8", "replace")
            self.check("its number is in no argument, no environment and no log", shown and window.pictures and not any(n in shown + log for n in window.pictures))
            self.check("it closes when asked", window.tell("leave") or (window.wait("ended", 5) or (0, ""))[1] == "closed", window.lines)
        self.put_away(place)
        self.never_loads(place)
        self.draws_late(place)
        self.out_before_its_there(place)
        self.busy_inside(place)
        self.popups()
        # Without that wall it would hear them: so the trial's key is one that reaches a page.
        with self.window("inside", inside=place, TRIAL_WALLS="false") as window:
            window.wait("opened")
            window.page(keys=True)
            struck = self.struck_here(window)
            self.check("without walls a real key reaches the hidden page", {"keydown", "keyup"} <= struck, struck)
        for fault in ("system", "calls", "number", "drawn"):
            with self.window("inside", inside=place, TRIAL_FAULT=fault, TRIAL_TO_DRAW=2000, TRIAL_ANY_SYSTEM="false" if fault == "system" else "true") as window:
                opened = window.wait("opened", 10)
                state = window.value("now()")
                # Its page hears of its window's size a moment after the window has it.
                until = time.monotonic() + 1
                while state["width"] != 900 and time.monotonic() < until:
                    time.sleep(0.05)
                    state = window.value("now()")
                right = opened and window.all("own-window") == [] and window.wait("own-window", 0) and not window.pictures and state["width"] == 900 and not state["hidden"]
                self.check(f"without {fault}: a window of its own after {opened and round(opened[0])} ms", right, (window.lines, state))
                self.its_own(window, f"without {fault}", asked=False)
                window.tell("in " + json.dumps(place))
                time.sleep(1)
                inside = window.value("now()")["width"] == 480
                self.check(f"without {fault}: asked in, it says where it is", inside == (fault == "drawn") == bool(window.pictures), (window.lines, inside))

    def heard_inside(self, window):
        held = {"shift": False, "control": False, "option": False, "caps_lock": False}

        def key(press, code, text, plain=None, **more):
            window.page(key={"press": press, "code": code, "text": text, "plain": plain or text, "held": {**held, **more}})

        def mouse(act, x, y, **more):
            window.page(mouse={"act": act, "at": {"x": x, "y": y}, "held": {**held, **more}})

        def heard(what, *right, kinds=None):
            time.sleep(0.3)
            found = [h for h in window.value("take()") if not kinds or h[0] in kinds]
            self.check(what, found == [list(r) for r in right], found)

        def now(what, **right):
            time.sleep(0.3)
            state = window.value("now()")
            self.check(what, all(state[k] == v for k, v in right.items()), state)

        now("it has its place, and not the keys", width=480, height=320, scale=2, hidden=False, focus=False)
        window.page(place={"width": 300, "height": 200, "scale": 1})
        now("another place, on an ordinary display", width=300, height=200, scale=1)
        key("down", 13, "w")
        heard("without the keys it hears none")
        window.page(keys=True)
        now("it has the keys", focus=True)
        key("down", 13, "w"), key("again", 13, "w"), key("up", 13, "w")
        heard("a key, held for a while", ["keydown", "KeyW", "w", False, False, True], ["keydown", "KeyW", "w", True, False, True], ["keyup", "KeyW", "w", False, False, True])
        key("down", 56, "", shift=True), key("down", 13, "W", shift=True)
        window.page(keys=False)
        heard("the keys are taken while two are down: both are released", ["keydown", "ShiftLeft", "Shift", False, True, True], ["keydown", "KeyW", "W", False, True, True],
              ["keyup", "ShiftLeft", "Shift", False, False, True], ["keyup", "KeyW", "W", False, False, True])
        now("and it knows", focus=False)
        window.page(keys=True)
        buttons = ["mousedown", "mouseup", "dblclick", "contextmenu"]
        for clicks in (1, 2):
            mouse({"down": ["left", clicks]}, 150, 100), mouse({"up": ["left", clicks]}, 150, 100)
        heard("a double click", ["mousedown", 0, 150, 100, 1, False], ["mouseup", 0, 150, 100, 1, False], ["mousedown", 0, 150, 100, 2, False],
              ["mouseup", 0, 150, 100, 2, False], ["dblclick", 0, 150, 100, 2, False], kinds=buttons)
        mouse({"down": ["right", 1]}, 151, 101), mouse({"up": ["right", 1]}, 151, 101)
        heard("the right button", ["mousedown", 2, 151, 101, 1, False], ["contextmenu", 2, 151, 101, 0, False], ["mouseup", 2, 151, 101, 1, False], kinds=buttons)
        mouse({"down": ["middle", 1]}, 152, 102), mouse({"up": ["middle", 1]}, 152, 102)
        heard("the middle one", ["mousedown", 1, 152, 102, 1, False], ["mouseup", 1, 152, 102, 1, False], kinds=buttons)
        mouse("move", 20.0, 90.0, shift=True), mouse("move", 21.0, 91.0, shift=True)
        time.sleep(0.3)
        found = [h[2:4] + h[5:] for h in window.value("take()") if h[0] == "mousemove"]
        self.check("moves", found and found[-1] == [21, 91, True], found)
        window.page(scroll={"at": {"x": 40, "y": 60}, "right": 0, "down": -30, "held": {**held, "shift": True}})
        time.sleep(0.3)
        found = [h for h in window.value("take()") if h[0] == "wheel"]
        self.check("a scroll, where the pointer is", len(found) == 1 and found[0][2] == 30 and found[0][3:] == [40, 60, True], found)
        mouse({"down": ["left", 1]}, 50, 10), mouse({"up": ["left", 1]}, 50, 10)
        key("down", 0, "å"), key("up", 0, "å")
        now("a letter in a field", field="å")
        window.value("take()")
        # Longer than a page may leave without an answer: it's told it's hidden, not taken for stuck.
        key("down", 13, "w"), mouse({"down": ["left", 1]}, 150, 100)
        window.page(shown=False)
        time.sleep(0.5)
        found = [h[:2] for h in window.value("take()")]
        self.check("put away: what it holds is released", ["keyup", "KeyW"] in found and ["mouseup", 0] in found, found)
        before = window.value("now()")
        time.sleep(7)
        after = window.value("now()")
        self.check("put away: hidden, and it draws nothing", after["hidden"] and after["frames"] == before["frames"] and not window.wait("ended", 0), (before, after, window.lines))
        window.page(shown=True)
        time.sleep(0.5)
        again = window.value("now()")
        self.check("shown again: it goes on", not again["hidden"] and again["frames"] > after["frames"], again)
        for odd in ('page {"place":{"width":0,"height":200,"scale":2}}', 'page {"key":{"code":13}}', "page out", 'in {"width":1e9,"height":1,"scale":1}'):
            window.tell(odd)
        now("what the app never says changes nothing", width=300, height=200, hidden=False)

    def out_and_in(self, window, place):
        before = window.value("now()")
        # What it had last must not be there the next time.
        window.page(keys=True)
        window.page(shown=False)
        window.tell("out")
        said = window.wait("own-window", 5)
        time.sleep(0.5)
        out = window.value("now()")
        frame = self.its_own(window, "out", asked=True)
        # A window cut short by a low display has that much less for its page, under its title.
        whole = out["height"] == 700 if not frame or frame["h"] > 700 else 0 < frame["h"] - out["height"] < 60
        self.check("out: the same page in a window of its own", said and out["started"] == before["started"] and out["width"] == 900 and whole and not out["hidden"], out)
        window.page(place={"width": 200, "height": 100, "scale": 2})
        time.sleep(0.3)
        self.check("out: the app gives it no place", window.value("''+innerWidth") == 900)
        pictures = len(window.pictures)
        window.tell("in " + json.dumps(place))
        time.sleep(1)
        inside = window.value("now()")
        self.check("in again: the same page, and its number", len(window.pictures) == pictures + 1 and inside["started"] == before["started"] and inside["width"] == 480 and not inside["focus"], inside)
        self.check("in again: nobody can see its window", self.in_sight(window) == [], self.in_sight(window))
        held = {"shift": False, "control": False, "option": False, "caps_lock": False}
        # Its window had the keys, and macOS may be a moment late to take them.
        for has in (False, True):
            window.page(keys=has)
            found = self.struck_here(window)
            self.check(f"in again, {'with' if has else 'without'} the keys: nothing real reaches the hidden page", found == set(), found)
        window.page(keys=False)
        window.value("take()")
        window.page(key={"press": "down", "code": 13, "text": "w", "plain": "w", "held": held})
        for act in ({"down": ["left", 1]}, {"up": ["left", 1]}):
            window.page(mouse={"act": act, "at": {"x": 150, "y": 100}, "held": held})
        time.sleep(0.3)
        heard = [h[0] for h in window.value("take()")]
        self.check("in again: a click is heard, and no key until it's given them", "mousedown" in heard and "keydown" not in heard, heard)
        window.page(keys=True)
        window.page(key={"press": "down", "code": 13, "text": "w", "plain": "w", "held": held})
        window.page(keys=False)
        time.sleep(0.3)
        heard = [h[0] for h in window.value("take()") if h[0].startswith("key")]
        self.check("in again: then it hears them", heard == ["keydown", "keyup"], heard)

    @staticmethod
    def struck_here(window):
        """What the page hears of a key and a press that macOS hands its program."""
        window.value("take()")
        window.tell("strike")
        time.sleep(0.4)
        return {h[0] for h in window.value("take()") if h[0] in ("keydown", "keyup", "mousedown", "mouseup")}

    @staticmethod
    def in_sight(window):
        """Those of its windows that somebody could see: on a display, and not see-through."""
        return [w for w in window.ask("windows") or [] if w["alpha"] > 0 and w["seen"]]

    def its_own(self, window, when, asked):
        """It has one window that can be seen, and took the front only if somebody asked. The
        window's frame, if it's as it should be."""
        for _ in range(20):
            seen = self.in_sight(window)
            if seen:
                break
            time.sleep(0.05)
        # 900 by 700 and its title. Where the display hasn't that much room between the menu bar
        # and the Dock, as GitHub's of 1024 by 768, macOS makes it as tall as there is room.
        room = window.ask("room")
        tall = bool(seen) and (700 < seen[0]["h"] < 760 or bool(room) and seen[0]["h"] < 760 and abs(seen[0]["h"] - room) <= 1)
        right = len(seen) == 1 and seen[0]["alpha"] == 1 and seen[0]["w"] == 900 and tall
        self.check(f"{when}: its window can be seen", right, (seen, f"room for {room}"))
        self.check(f"{when}: it comes to the front{'' if asked else ' only when asked'}", window.said("to-the-front") == asked, window.lines)
        self.check(f"{when}: it can be heard", window.ask("silent") is False, window.lines)
        return seen[0] if right else None

    def put_away(self, place):
        """Put away before it's there: nothing happens until it's shown again."""
        for fault in (None, "number", "drawn"):
            with self.window("inside", inside=place, TRIAL_TO_DRAW=2000, **({"TRIAL_FAULT": fault} if fault else {})) as window:
                window.page(shown=False)
                time.sleep(4)
                quiet = not window.wait("own-window", 0) and not window.wait("opened", 0) and self.in_sight(window) == [] and window.ask("silent")
                self.check(f"put away with {fault or 'nothing'} wrong: unseen and silent", quiet, window.lines)
                window.page(shown=True)
                opened = window.wait("opened", 5)
                own = window.wait("own-window", 0)
                self.check(f"shown again with {fault or 'nothing'} wrong: {'its own window' if fault else 'inside'}", opened and bool(own) == bool(fault) != bool(window.pictures), window.lines)
                if fault:
                    self.its_own(window, "shown again", asked=False)
                else:
                    self.check("shown again: it can be heard", window.ask("silent") is False, window.lines)

    def never_loads(self, place):
        """A page that never says it's loaded: it isn't out of sight for long, and no limit waits for it."""
        with self.window("chain", inside=place, TRIAL_TO_LOAD=2500) as window:
            time.sleep(1.5)
            # On a slow computer the page isn't there yet, and nothing answers for it.
            state, end = window.value("now()"), time.perf_counter() + 10
            while not (isinstance(state, dict) and state["links"] > 3) and time.perf_counter() < end and not window.wait("opened", 0):
                time.sleep(0.1)
                state = window.value("now()")
            waits = isinstance(state, dict) and not window.wait("opened", 0) and self.in_sight(window) == [] and window.ask("silent") and state["state"] == "interactive" and state["links"] > 3
            self.check("a page that never finishes loading: unseen and silent at first", waits, (window.lines, state))
            opened = window.wait("opened", 5)
            self.check(f"then a window of its own after {opened and round(opened[0])} ms", opened and window.wait("own-window", 0) and not window.pictures, window.lines)
            self.its_own(window, "then", asked=False)
        with self.window("chain", TRIAL_TO_LOAD=1500) as window:
            window.INSIDE or self.check("in its own window it counts as there", window.wait("opened", 5) and not window.wait("own-window", 0), window.lines)
        for end, script, limits in [("too-big", "self.all = []; setInterval(() => all.push(new Uint8Array(20 << 20).fill(7)), 20); 'ok'", {"TRIAL_MAX_MEMORY": 700 << 20}),
                                    ("stuck", "setTimeout(() => { for (;;); }, 50); 'ok'", {"TRIAL_PATIENCE": 3, "TRIAL_GIVES_UP": 16})]:
            with self.window("chain", inside=place, TRIAL_TO_LOAD=30000, **limits) as window:
                # Run before the page is there, the script lands in the empty one that the page then replaces,
                # and nothing grows or hangs. A slow computer needs more than a second for the page.
                there, wait = window.value("now()"), time.perf_counter() + 10
                while not isinstance(there, dict) and time.perf_counter() < wait and not window.wait("ended", 0):
                    time.sleep(0.1)
                    there = window.value("now()")
                window.run(script)
                ended = window.wait("ended", 15)
                self.check(f"while it loads: {end}", isinstance(there, dict) and ended and ended[1] == end and not window.wait("opened", 0), (there, window.lines))

    def draws_late(self, place):
        """A page that is drawn long after it has loaded, as on a computer that's busy or short of memory."""
        for shown, limits, inside in (("inside", {}, True), ("a window of its own once its time is over", {"TRIAL_TO_DRAW": 2000}, False)):
            with self.window("inside", inside=place, TRIAL_FAULT="late", **limits) as window:
                opened = window.wait("opened", 30)
                own = window.wait("own-window", 0)
                in_time = opened and (opened[0] >= 5000 or not inside)
                right = in_time and bool(own) != inside and bool(window.pictures) == inside
                self.check(f"a page that draws late: {shown}, after {opened and round(opened[0])} ms", right, window.lines)

    def out_before_its_there(self, place):
        """Asked out and in again before its page may load: it was on the screen, and leaves it as a window that was."""
        with self.window("inside", inside=place, TRIAL_LOCKS_AFTER=4000) as window:
            window.tell("out")
            out = window.wait("own-window", 3)
            # It says so a moment before the system has put it on the screen.
            seen, wait = self.in_sight(window), time.perf_counter() + 2
            while not seen and time.perf_counter() < wait:
                time.sleep(0.05)
                seen = self.in_sight(window)
            window.tell("in " + json.dumps(place))
            # It went in once when it opened: the second time is this one.
            wait = time.perf_counter() + 3
            while len(window.all("went-in")) < 2 and time.perf_counter() < wait:
                time.sleep(0.05)
            went = window.all("went-in")[1:]
            time.sleep(0.3)
            early = out and seen and went == ["true"] and self.in_sight(window) == [] and not window.wait("opened", 0)
            self.check("out and in before its page may load: it leaves the screen as a window that was on it", early, (out, seen, went, window.lines))
            self.check("then it opens inside", window.wait("opened", 15) and window.pictures and self.in_sight(window) == [], window.lines)

    def busy_inside(self, place):
        """A page inside the app that doesn't answer: the app is told, and only a window of its own asks."""
        with self.window("silent", inside=place, TRIAL_GIVES_UP=240) as window:
            window.wait("opened")
            window.run("silent(600000)")
            busy = window.wait("busy", 20)
            self.check("inside the app: the app hears that it's busy, and nothing shows", busy and window.ask("question") is False and self.in_sight(window) == [], window.lines)
            window.tell("out")
            out = window.wait("own-window", 5)
            self.check("taken out while it's busy: asked in its window", out and window.ask("question") is True, window.lines)
            window.tell("in " + json.dumps(place))
            time.sleep(1)
            self.check("back inside: not asked there", window.ask("question") is False and self.in_sight(window) == [] and not window.wait("ended", 0), window.lines)

    def talk(self):
        """What a page says and hears through `yapp`: as it was said, to one that listens late too, and nothing a page may not say."""
        def hear(window, kind, who, m):
            window.tell("hear " + json.dumps({kind: {"from": who, "m": m}}, separators=(",", ":")))

        def said(window):
            # That a page listens is told the app too, and is no word of the page's.
            return [json.loads(line) for line in window.all("talk") if line != '"listens"']

        berries = "bl\u00e5b\u00e6r \u2028 \U0001fad0 ' \" \\ </script>"
        with self.window("talk") as window:
            # Before its page is there, and long before it listens.
            for heard in [("say", {"seat": 1}, {"n": 1}), ("now", {"seat": 2}, [1, 1]), ("say", "program", berries),
                          ("now", {"seat": 2}, [2, 2]), ("now", "program", 12)]:
                hear(window, *heard)
            window.wait("opened")
            hear(window, "say", {"seat": 1}, {"n": 2}), hear(window, "now", {"seat": 2}, [3, 3])
            time.sleep(1)
            early, counts = window.value("state()"), window.ask("talked")
            self.check("what it says at once arrives, as it said it", window.all("talk") == ['{"say":{"to":"program","m":{"hello":"first"}}}'], window.lines)
            waits = isinstance(early, dict) and early["heard"] == [] and early["has"] == ["hear", "lead", "me", "now", "people", "program", "say", "score"] and counts and counts["waiting"] > 0 and not counts["let_go"]
            self.check("before it listens it hears nothing, and all of it waits", waits, (early, counts))
            time.sleep(max(0, 6 - early["since"] / 1000) if isinstance(early, dict) else 6)
            late, counts = window.value("state()"), window.ask("talked")
            # In order, and of where somebody stands only the newest.
            right = [[{"n": 1}, 1], [berries, "program"], [12, "program"], [{"n": 2}, 1], [[3, 3], 2]]
            heard = late["heard"] if isinstance(late, dict) else None
            self.check("listening after 5 seconds, it missed nothing", heard and [h[:2] for h in heard] == right and all(h[2] >= 5000 for h in heard) and not counts["waiting"] and not counts["let_go"], (late, counts))
            hear(window, "say", {"seat": 9}, None)
            window.run("yapp.say({a: [1, 0.30000000000000004]}); yapp.say('to one', 3); yapp.say(null, 'lead'); yapp.now({x: 1.5}); 'ok'")
            time.sleep(0.5)
            right = [{"say": {"to": "all", "m": {"a": [1, 0.30000000000000004]}}}, {"say": {"to": {"seat": 3}, "m": "to one"}},
                     {"say": {"to": "lead", "m": None}}, {"now": {"m": {"x": 1.5}}}]
            now = window.value("state()")
            self.check("then it hears at once, and says to whom it likes", said(window)[1:] == right and isinstance(now, dict) and now["heard"][-1][:2] == [None, 9], (window.all("talk"), now))
            window.run("yapp.score('4 of 6 tries'); yapp.score(7); yapp.score(); 'ok'")
            time.sleep(0.5)
            scores = [word["score"]["text"] for word in said(window) if "score" in word]
            self.check("how it goes is told the app as text, and nothing takes it back", scores == ["4 of 6 tries", "7", ""], window.all("talk"))
            two = [{"seat": 1, "name": "Ada"}, {"seat": 2, "name": berries}]
            window.tell("hear " + json.dumps({"here": {"me": 2, "lead": 1, "people": two, "program": True}}, separators=(",", ":"), ensure_ascii=False))
            time.sleep(0.5)
            here = window.value("JSON.stringify([yapp.me, yapp.lead, yapp.people, yapp.program])")
            now = window.value("state()")
            self.check("it knows who is there, by seat and name, and that the program is", here == [two[1], 1, two, True] and isinstance(now, dict) and now["heard"][-1][:2] == [{"here": {"me": two[1], "lead": 1, "people": two, "program": True}}, "yapp"], (here, now))
            for odd in ('hear {"say":{"from":"yapp","m":1}}', 'hear {"here":{"me":1,"lead":1,"people":[{"seat":1,"name":"Ada","id":7}],"program":false}}', 'hear {"say":{"from":{"seat":1},"m":1},"x":1}', 'hear {"say":{"m":1,"from":{"seat":1}}}',
                        'hear "afresh"', "hear", 'hear {"shout":{"from":"program","m":1}}'):
                window.tell(odd)
            time.sleep(0.5)
            after = window.value("state()")
            self.check("what the app never says, the page never hears", isinstance(after, dict) and len(after["heard"]) == len(now["heard"]), after)
        with self.window("talk") as window:
            # More than may wait for a page that doesn't listen yet.
            for number in range(20):
                hear(window, "say", "program", "x" * 60000 + str(number))
            window.wait("opened")
            time.sleep(6.5)
            late, counts = window.value("state()"), window.ask("talked")
            heard = late["heard"] if isinstance(late, dict) else None
            told = heard and heard[0][:2] == [{"missed": True}, "yapp"] and len(heard) < 4 and counts["let_go"] >= 17
            self.check("more than a megabyte before it listens: let go, and it hears that first", told and "afresh" in said(window), (heard and [h[1:] for h in heard], counts, [line[:40] for line in window.all("talk")]))
        mark = "rude-7f3a"
        with self.window("rude") as window:
            window.wait("opened")
            time.sleep(1.5)

            def step(script):
                before = window.ask("talked")
                posted = window.value(f"String({script})")
                time.sleep(1.5)
                after = window.ask("talked")
                return posted, {word: after[word] - before[word] for word in ("passed", "too_long", "too_many", "unknown")}

            posted, counts = step("rude.other()")
            # Each is counted: as none of ours, or past the 30 a second that are looked at.
            refused = isinstance(posted, int) and posted > 40 and counts["unknown"] >= 30 and counts["unknown"] + counts["too_many"] == posted and not counts["passed"]
            self.check(f"other words, {posted} of them: none gets through", refused and window.all("talk") == [], (posted, counts, window.all("talk")))
            posted, counts = step("rude.framed()")
            frame = window.value("JSON.stringify(rude.frame)")
            alone = isinstance(frame, dict) and frame["has"] == "undefined" and not counts["passed"] and window.all("talk") == []
            self.check("a frame has no yapp, and a right word it posts is nobody's", alone, (frame, counts, window.all("talk")))
            posted, counts = step("rude.long()")
            self.check("too long: none gets through", posted in (4, 5) and counts["too_long"] == posted and not counts["passed"] and window.all("talk") == [], (posted, counts))
            posted, counts = step("rude.longest()")
            sizes = [len(json.dumps(word.get("say", word.get("now"))["m"])) for word in said(window)]
            self.check("as long as it may be: whole", counts["passed"] == 2 and sizes == [16 << 10, 1 << 10], (counts, sizes))
            posted, counts = step("rude.odd()")
            right = "a line\nended crashed\r\ntalk \u2028 \u0000 \x7f \x85 bl\u00e5b\u00e6r \U0001fad0 \\ \""
            last = said(window)[-1] if window.all("talk") else None
            self.check("what a line can't hold is said all the same, as one line", last == {"say": {"to": "all", "m": right}} and not window.wait("ended", 0), (last, counts))
            before = len(window.all("talk"))
            posted, counts = step("rude.many(5000)")
            got = [word["say"]["m"] for word in said(window)[before:]]
            few = 30 <= len(got) <= 80 and got[:30] == list(range(30)) and got == sorted(got) and counts["too_many"] == 5000 - counts["passed"]
            self.check(f"too many: {len(got)} of 5000 get through, the first ones", few, (got[:5], counts))
            time.sleep(1)
            before = len(window.all("talk"))
            posted, counts = step("rude.much(30)")
            got = len(window.all("talk")) - before
            self.check(f"too much: {got} of 30 large ones get through", 4 <= got <= 20 and counts["too_many"] == 30 - counts["passed"], counts)
            time.sleep(1)
            window.run("rude.listen(200)")
            window.tell('hear {"say":{"from":"program","m":"still heard"}}')
            time.sleep(0.5)
            heard = window.value("JSON.stringify(rude.heard)")
            self.check("saying more than it may, it's heard all the same when it listens", heard == [["still heard", "program"]], heard)
            window.run("rude.flood()")
            time.sleep(1)
            before, began = len(window.all("talk")), time.perf_counter()
            time.sleep(6)
            got, took = len(window.all("talk")) - before, time.perf_counter() - began
            counts, size = window.ask("talked"), window.size()
            calm = got <= 30 * took + 35 and counts and counts["too_many"] > 10000 and window.run("'here'") == "here" and not window.wait("ended", 0)
            self.check(f"a flood without end: {got} in {took:.1f} s get through, and the window goes on", calm, (got, counts, size, window.lines[-3:]))
        if sys.platform == "win32":
            self.from_nowhere()
        log = b"".join(window.errors).decode("utf-8", "replace")
        own = [line for line in window.all("talk") if mark in line]
        self.check("nothing a page said is in the log, and nothing of what was refused is passed on", mark not in log and not own, (log[-400:], [line[:60] for line in own[:2]]))

    def busy(self):
        """A page that doesn't answer: somebody is asked and it isn't ended. Only one that is silent for good is, and it closes meanwhile."""
        # A window of its own asks in it. One inside the app leaves that to the app.
        asks = sys.platform in ("darwin", "win32") and not GameWindow.INSIDE
        with self.told_to_be_silent("silent for 20 seconds", 20000) as (window, began):
            if not window:
                return
            busy, after = window.wait("busy", 20), time.perf_counter() - began
            self.check(f"silent for 5 seconds: after {after:.1f} s it's busy, and not ended", busy and 4 < after < 12 and not window.wait("ended", 0), window.lines)
            if sys.platform in ("darwin", "win32"):
                self.check("asked in its window" if asks else "nothing is asked where nobody sees it", self.soon(lambda: window.ask("question") is asks), window.lines)
            answers, after = window.wait("answers", 40), time.perf_counter() - began
            goes_on = answers and 18 < after < 40 and window.run("'here'") == "here" and window.said("busy") == 1 and not window.wait("ended", 0)
            self.check(f"silent for 20 seconds: after {after:.1f} s it answers and goes on", goes_on, window.lines)
            if sys.platform in ("darwin", "win32"):
                self.check("and nothing is asked any more", self.soon(lambda: window.ask("question") is False), window.lines)
            ticks = window.value("String(ticks)")
            time.sleep(2.5)
            self.check("its page runs as before", isinstance(ticks, int) and window.value("String(ticks)") > ticks, ticks)
        # For good: 3 minutes with us, 25 seconds here.
        for what, answer, end in [("Close", "answer close", "closed"), ("Wait", "answer wait", "stuck"), ("no answer", None, "stuck"), ("the app closes it", "leave", "closed")]:
            if answer and answer.startswith("answer") and not asks:
                continue
            # More looks than a page that loads is left alone for (80), or it would end unasked.
            with self.told_to_be_silent(f"silent for good, {what}", 600000, TRIAL_GIVES_UP=100) as (window, began):
                if not window:
                    continue
                busy = window.wait("busy", 20)
                answer and window.tell(answer)
                if sys.platform in ("darwin", "win32") and end == "stuck":
                    # Waited for, it isn't asked about again: it has until it's given up on.
                    time.sleep(1)
                    wanted = asks and not answer
                    right = self.soon(lambda: window.ask("question") is wanted)
                    self.check(f"silent for good, {what}: {'still asked' if wanted else 'nothing is asked'}", right, window.lines)
                ended, after = window.wait("ended", 60), time.perf_counter() - began
                # 100 looks are 25 seconds, and a slow computer only takes longer for them.
                in_time = after < 20 if end == "closed" else 23 < after < 60
                right = busy and ended and ended[1] == end and in_time and len(window.all("ended")) == 1 and not window.said("answers")
                self.check(f"silent for good, {what}: {end} after {after:.1f} s", right, window.lines)

    @contextlib.contextmanager
    def told_to_be_silent(self, what, milliseconds, **limits):
        """The window of a page that was told to be silent, and since when. A page needed up to 14 seconds to be there on GitHub's
        Windows, and once it wasn't after 20: that one was told nothing, so what's asked here can't be asked of it, and another one is
        opened. But somebody has to be asked about it too, and then it goes on, or is given up on where the trial has that come early.
        One that ends in any other way is wrong, however well the next one does."""
        for _ in range(3):
            with self.window("silent", **limits) as window:
                there = window.wait("opened")
                if there and not window.said("busy"):
                    began = time.perf_counter()
                    window.run(f"silent({milliseconds})")
                    yield window, began
                    return
                print(f"      {what}: the page {f'was there after {there[0] / 1000:.1f} s' if there else 'never was there'}, and was told nothing")
                busy, ended, gone = window.wait("busy", 0), window.wait("ended", 0), window.said("gone")
                given_up_on = "TRIAL_GIVES_UP" in limits and ended and ended[1] == "stuck" and busy and busy[0] < ended[0]
                self.check(f"{what}: somebody is asked about a page that isn't there, and it's only ended as stuck", busy and (given_up_on or not ended and not gone), window.lines)
        self.not_known(what, "the page wasn't there in time, three times")
        yield None, 0

    def soon(self, question, seconds=5):
        """Whether the answer is yes before long."""
        end = time.perf_counter() + seconds
        while not (yes := question()) and time.perf_counter() < end:
            time.sleep(0.1)
        return bool(yes)

    def strike(self, window, *keys):
        """Presses these keys together, one time, once the window has the keys. Never for another."""
        if self.soon(window.in_front, 15):
            strike(*keys)
        else:
            self.check("the window has the keys", False, (front(), window.lines))

    def struck(self):
        """The window's own keys on Windows, really pressed, and the bar as it's seen. Only on
        GitHub: this takes the keys from whoever is at the computer."""
        if sys.platform != "win32" or GameWindow.INSIDE:
            return
        if not os.environ.get("GITHUB_ACTIONS"):
            print("      left out: it would take your keys")
            return
        control, w, f11, escape = 0x11, 0x57, 0x7A, 0x1B

        def has(window, wanted):
            return self.soon(lambda: window.ask("screen") is wanted, 15)

        looks = []

        # `question` and `is_seen` ask Windows whose window is there. What's drawn, only this sees.
        def seen(window):
            looks.clear()

            def look():
                looks.append(window.bar())
                if not looks[-1]:
                    return False
                own, letters, ends = looks[-1]
                # Its own colour at both ends, and letters on it. Else the page lies over it.
                return ends and all(at == own for at in ends) and own in letters and len(set(letters)) > 1
            return self.soon(look, 10)

        def different():
            """What was seen instead: a bar that goes by itself is gone by the time it's told."""
            return [look for n, look in enumerate(looks) if look not in looks[:n]][:4]

        with self.window("plain", TRIAL_QUIET="false") as window:
            window.wait("opened")
            self.check("no bar over a page that answers", not window.bar(), window.bar())
            self.strike(window, f11)
            # First the bar: it's there for four seconds.
            said = seen(window)
            self.check("F11 fills the screen", has(window, True), window.lines)
            self.check("and the bar says how to leave", said, different())
            self.check("the bar goes by itself", self.soon(lambda: not window.bar(), 15), window.bar())
            self.strike(window, escape)
            self.check("Esc leaves it", has(window, False), window.lines)
            self.strike(window, control, w)
            ended = window.wait("ended", 30)
            self.check("Ctrl+W closes it", ended and ended[1] == "closed", window.lines)
        with self.window("silent", TRIAL_QUIET="false") as window:
            window.wait("opened")
            self.strike(window, f11)
            has(window, True)
            window.run("silent(600000)")
            time.sleep(1)
            self.strike(window, escape)
            self.check("Esc leaves the full screen of a page that hangs", has(window, False), window.lines)
            self.check("then the question is there, to be read", window.wait("busy", 20) and seen(window), (different(), window.lines))
            self.strike(window, f11)
            self.check("F11 works while it has the keys", has(window, True), window.lines)
            self.strike(window, escape)
            waits = has(window, False) and self.soon(lambda: window.ask("question") is False)
            self.check("Esc leaves that, and waits", waits, window.lines)
        with self.window("silent", TRIAL_QUIET="false") as window:
            window.wait("opened")
            window.run("silent(600000)")
            window.wait("busy", 20)
            self.strike(window, control, w)
            ended = window.wait("ended", 30)
            self.check("Ctrl+W closes it while the question has the keys", ended and ended[1] == "closed", window.lines)

    def screen(self):
        """The full screen on Windows is the window's, for a person's key. A page never gets it."""
        if sys.platform != "win32":
            return

        def has(window, wanted, seconds=15):
            return self.soon(lambda: window.ask("screen") is wanted, seconds)

        with self.window("plain") as window:
            window.wait("opened")
            self.check("the window begins as a window", has(window, False), window.lines)
            pressed = window.press(FILL) and self.soon(lambda: window.value("String(window.pressed)") is True)
            self.check("a page that somebody pressed asks for the screen", pressed, window.lines)
            self.check("and doesn't get it", not has(window, True, 2), window.lines)
            window.tell("fill")
            self.check("the window gets it", has(window, True), window.lines)
            window.tell("fill")
            self.check("and gives it back", has(window, False), window.lines)
        with self.window("silent") as window:
            window.wait("opened")
            window.tell("fill")
            has(window, True)
            window.run("silent(600000)")
            busy = window.wait("busy", 20)
            self.check("one that hangs with the screen: the question lies over it", busy and self.soon(lambda: window.ask("question")), window.lines)
            window.tell("fill")
            self.check("and the screen comes back all the same", has(window, False), window.lines)
            window.tell("answer close")
            ended = window.wait("ended", 30)
            self.check("and Close closes it", ended and ended[1] == "closed", window.lines)

    def popups(self):
        """All that macOS would open for a page in a window or menu of its own, pressed one by one."""
        held = {"shift": False, "control": False, "option": False, "caps_lock": False}
        with self.window("popups", inside={"width": 480, "height": 480, "scale": 2}) as window:
            window.wait("opened")
            window.tell("watch")
            window.page(keys=True)
            names = window.value("JSON.stringify(Object.keys(rows))")
            came = {}
            # Not the tooltip: it waits for the real pointer.
            opens = ("select", "date", "colour", "datalist", "bubble")

            def windows(since):
                return [what for what in window.all("refused")[since:] if what.startswith("window")]

            for row, name in enumerate(names):
                before = len(window.all("refused"))
                at = {"x": 186, "y": row * 24 + 10}
                for act in ("move", {"down": ["left", 1]}, {"up": ["left", 1]}):
                    window.page(mouse={"act": act, "at": at, "held": held})
                time.sleep(0.5)
                for code, text in ((49, " "), (0, "o")):
                    for press in ("down", "up"):
                        window.page(key={"press": press, "code": code, "text": text, "plain": text, "held": held})
                    time.sleep(0.3)
                if name == "tooltip":
                    time.sleep(2.5)
                if name in opens:
                    # A slow one would be noted under the next name.
                    self.soon(lambda: windows(before))
                came[name] = sorted(set(window.all("refused")[before:]))
            print("      what was refused:", {name: what for name, what in came.items() if what})
            opened = window.all("window-opened")
            self.check("nothing of the system's opened outside the place", not opened and window.run("'here'") == "here", opened or window.lines[-5:])
            pressed = window.value("JSON.stringify([...pressed])")
            self.check("and all of them were pressed", pressed == list(range(len(names))), pressed)
            silent = [name for name in opens if not any(w.startswith("window") for w in came[name])]
            self.check("each of them wanted to open one", not silent, silent)
        # What was refused must not come with the window either, as it's shown again or goes out.
        with self.window("popups", inside={"width": 480, "height": 480, "scale": 2}) as window:
            window.wait("opened")
            window.page(keys=True)
            for act in ({"down": ["left", 1]}, {"up": ["left", 1]}):
                window.page(mouse={"act": act, "at": {"x": 186, "y": names.index("date") * 24 + 10}, "held": held})
            time.sleep(1)
            wanted = window.said("refused window WKDateTimePickerWindow")
            before = window.ask("windows")
            window.page(shown=False)
            window.page(shown=True)
            time.sleep(0.5)
            again = window.ask("windows")
            window.tell("out")
            window.wait("own-window", 5)
            time.sleep(0.5)
            out = window.ask("windows")
            self.check("a refused one doesn't come later", wanted and [len(before), len(again), len(out)] == [1, 1, 1], (wanted, before, again, out))

    def from_nowhere(self):
        """A page may go to about:blank, where it still has a way to post. Nothing from there is a game's."""
        word = json.dumps({"say": {"to": "all", "m": "a right word"}}, separators=(",", ":"))
        post = f"chrome.webview.postMessage({json.dumps(word)}); 'posted'"
        with self.window("rude") as window:
            window.wait("opened")
            window.run(post)
            here = self.soon(lambda: window.all("talk") == [word])
            window.run("setTimeout(() => location = 'about:blank'); 'goes'")
            gone = self.soon(lambda: window.run("location.href") == "about:blank")
            time.sleep(1)
            before = window.ask("talked")
            window.run(post)
            time.sleep(1)
            after = window.ask("talked")
            refused = after["unknown"] - before["unknown"] == 1 and after["passed"] == before["passed"] and window.all("talk") == [word]
            self.check("the same word gets through from the game's page and not from about:blank", here and gone and refused, (here, gone, before, after, window.all("talk")))

    def chess(self):
        """YAPP's own chess, as people get it. Without `yapp` its page stops before it has drawn anything, and the window is empty."""
        page = pack(HERE.parent.parent / "games" / "chess", self.scratch)
        with self.window(page) as window:
            window.wait("opened")
            drawn = self.soon(lambda: window.value("JSON.stringify(document.querySelectorAll('.board .light, .board .dark').length)") == 64)
            self.check("chess draws its board", drawn, window.lines)
            two = [{"seat": 1, "name": "Ada"}, {"seat": 2, "name": "Bo"}]
            window.tell("hear " + json.dumps({"here": {"me": 1, "lead": 1, "people": two, "program": True}}, separators=(",", ":")))
            asked = self.soon(lambda: any(json.loads(line).get("say", {}).get("to") == "program" for line in window.all("talk") if line.startswith("{")))
            self.check("and talks to its bot once it sits at a table", asked, window.lines)

    def game_opens(self):
        """The game given with --game."""
        if not self.game:
            return
        page = pack(pathlib.Path(self.game), self.scratch)
        with self.window(page) as window:
            opened = window.wait("opened")
            time.sleep(3)
            title, size = window.run("document.title"), window.size()
            refused = window.all("refused")
        self.check(f"{title!r} opens, seen after {opened and round(opened[0])} ms, {size and [s >> 20 for s in size]} MB", opened and title, window.lines)
        print("      refused:", sorted(set(refused)))


def too_old():
    """Whether the web view this run is about is one that YAPP refuses. By what the source says,
    not by what the window does: one that refused too much would pass."""
    wanted = os.environ.get("TRIAL_WEB_VIEW")
    if sys.platform != "win32" or not wanted:
        return False
    source = (HERE.parent.parent / "crates" / "web-game" / "src" / "held.rs").read_text(encoding="utf-8")
    oldest = re.search(r"^pub const OLDEST_WEBVIEW: u32 = (\d+);$", source, re.M)
    return int(wanted.split(".")[0]) < int(oldest[1])


def main():
    parts = "web_view ways leaving alone asks ends keep full selection inside talk chess busy screen struck game_opens".split()
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("parts", nargs="*", metavar="part", help=" ".join(parts))
    words.add_argument("--game")
    words.add_argument("--inside", action="store_true")
    given = words.parse_args()
    if given.inside:
        GameWindow.INSIDE = {"width": 900, "height": 700, "scale": 2}
    if too_old():
        print("this web view is older than the oldest a game opens in: only that none does is tried")
        parts = given.parts = ["refuses"]
    trial = Trial(given.game)
    try:
        if given.inside and (why := trial.not_inside()):
            print("no game can be inside the app here:", why)
            return
        for part in given.parts or parts:
            print(f"\n== {part}", flush=True)
            try:
                getattr(trial, part)()
            except Exception:
                trial.check(f"{part} ran to its end", False, traceback.format_exc())
    finally:
        for store in trial.used:
            forget(store, trial.stores)
        shutil.rmtree(trial.scratch, ignore_errors=True)
    print(f"\n{trial.wrong} wrong, {trial.unknown} not known")
    sys.exit(bool(trial.wrong or trial.unknown))


if __name__ == "__main__":
    main()
