"""A server of its own, two people in one workspace, and steps that say how they went.

Everything is made up and stays on this machine.
"""
import json
import subprocess
import time
import traceback
import urllib.error
import urllib.request
import uuid

from people import Person, likeness, patch

# How wide the list of channels is.
SIDEBAR = 304
# A window of `window`'s usual size.
KETTLE = (420, 338)
SERVER, PASSWORD = "http://127.0.0.1:7410", "only-for-this-machine-1"
WORDS = ("Good evening. The kettle is on, and the train leaves at seven. Can you hear me? One, two, three. "
         "Somebody took my umbrella.")
VOICES = {"alice": ["-v", "en-us", "-p", "60"], "bob": ["-v", "en-gb", "-p", "30"]}


class Trial:
    def __init__(self, app, program, work):
        self.app, self.program, self.work = app, program, work
        self.out = work / "out"
        self.out.mkdir(parents=True)
        self.results = []
        self.people = []
        # What stops with the rest: made-up people without an app's window.
        self.others = []
        self.server = None
        self.tokens, self.channels = {}, {}

    # ---- the server

    def serve(self):
        log = open(self.out / "server.log", "ab")
        self.server = subprocess.Popen(
            [self.program, "serve", "--migrate", "--bind", SERVER.removeprefix("http://"), "--data-dir",
             self.work / "server", "--no-official-bots", "--no-link-cards", "--docs"], stdout=log, stderr=log)
        for _ in range(300):
            time.sleep(0.1)
            try:
                urllib.request.urlopen(SERVER + "/healthz", timeout=2)
                return
            except OSError:
                assert self.server.poll() is None, "the server ended: " + (self.out / "server.log").read_text()[-600:]
        raise RuntimeError("the server doesn't answer")

    def ask(self, who, method, path, body=None):
        headers = {"content-type": "application/json", "yapp-features": "onboarding.v1,docs.v1"}
        if who:
            headers["authorization"] = "Bearer " + self.tokens[who]
        data = None if body is None else json.dumps(body).encode()
        for _ in range(30):
            try:
                with urllib.request.urlopen(urllib.request.Request(SERVER + path, data, headers, method=method),
                                            timeout=20) as answer:
                    text = answer.read()
                return json.loads(text) if text else None
            except urllib.error.HTTPError as e:
                if e.code != 429:  # too many at once: a moment later it goes
                    raise RuntimeError(f"{method} {path}: {e.code} {e.read()[:300]}") from e
                time.sleep(2)
        raise RuntimeError(f"{method} {path}: still too many after a minute")

    def furnish(self, others=()):
        """Alice, Bob and the others in Harbour, with #general and the voice channel lounge."""
        self.serve()
        for who in (*VOICES, *others):
            subprocess.run([self.program, "admin", "create-user", "--username", who,
                            *(["--admin"] if who == "alice" else [])],
                           input=PASSWORD + "\n", text=True, check=True, stdout=subprocess.DEVNULL)
            self.tokens[who] = self.ask(None, "POST", "/v1/sessions", {"username": who, "password": PASSWORD})["token"]
        self.place = place = self.ask("alice", "POST", "/v1/workspaces", {"name": "Harbour"})["workspace"]["id"]
        code = self.ask("alice", "POST", f"/v1/workspaces/{place}/invites", {"max_uses": 5})["code"]
        for who in ("bob", *others):
            self.ask(who, "POST", "/v1/invites/join", {"code": code})
        self.ask("alice", "POST", f"/v1/workspaces/{place}/channels",
                 {"name": "lounge", "kind": "public", "medium": "voice"})
        for here in self.ask("alice", "GET", "/v1/workspaces")["workspaces"]:
            self.channels = {channel["name"]: channel["id"] for channel in here["channels"]}

    def write(self, who, channel, body):
        self.ask(who, "POST", f"/v1/channels/{self.channels[channel]}/messages",
                 {"client_message_id": str(uuid.uuid4()), "body": body})

    # ---- the people

    def person(self, who, number, **how):
        voice = self.work / f"{who}.wav"
        subprocess.run(["espeak-ng", *VOICES[who], "-s", "150", "-a", "180", "-w", voice, WORDS], check=True)
        person = Person(who, number, self.app, SERVER, self.work, voice, **how)
        self.people.append(person)
        return person

    def step(self, name, needs=()):
        """Runs the function under it as a step, unless one it needs went wrong."""
        def wrap(fn):
            went = {r["step"] for r in self.results if r["ok"]}
            missing = [n for n in needs if n not in went]
            began = time.time()
            if missing:
                said, ok = f"not tried, it needs: {', '.join(missing)}", False
            else:
                try:
                    said, ok = fn(), True
                except Exception as e:
                    said, ok = f"{type(e).__name__}: {e}", False
                    with (self.out / "errors.txt").open("a") as errors:
                        errors.write(f"== {name}\n{traceback.format_exc()}\n")
                    self.keep(f"failed-{len(self.results):02}")
            self.results.append({"step": name, "ok": ok, "said": said, "seconds": round(time.time() - began, 1)})
            print(f"{'ok   ' if ok else 'FAULT'} {name}{f': {said}' if said else ''}", flush=True)
            (self.out / "results.json").write_text(json.dumps(self.results, indent=1))
        return wrap

    def keep(self, name):
        """How it is for each of them now."""
        for p in self.people:
            try:
                p.picture(name)
                p.names(name)
            except Exception as e:
                print(f"  (no {name} of {p.who}: {type(e).__name__})", flush=True)

    def end(self):
        """Stops everything; true if all went well."""
        for one in self.others:
            one.stop()
        for p in self.people:
            p.stop()
        if self.server:
            self.server.terminate()
        faults = [r["step"] for r in self.results if not r["ok"]]
        print(f"{len(self.results) - len(faults)} of {len(self.results)} went well"
              + (": not " + "; ".join(faults) if faults else ""), flush=True)
        return bool(self.results) and not faults


# ---- what people do

def sign_in(p):
    p.open()
    p.until("Sign in to YAPP", 60)
    p.press("Username")
    p.type(p.who)
    p.press("Password")
    p.type(PASSWORD)
    p.key("Return")
    end = time.time() + 30
    while p.there("Sign in to YAPP"):
        assert time.time() < end, f"{p.who} isn't signed in after 30 s"
        time.sleep(0.5)
    time.sleep(3)
    p.picture("signed-in")
    for name in ("Later", "Got it"):
        if p.there(name):
            p.press(name)
            time.sleep(1)


def go(p, where):
    """By the search, to a channel or what a command there is called."""
    p.key("ctrl+k")
    time.sleep(1)
    p.type(where)
    time.sleep(1)
    p.key("Return")
    time.sleep(1.5)


def join(p):
    go(p, "lounge")
    end = time.time() + 40
    # A seat of an app they closed is kept for a while: then it says Join here.
    while not (name := next((n for n in ("Join voice", "Join here") if p.there(n)), None)):
        assert time.time() < end, f"{p.who} finds no way to join"
        time.sleep(1)
    p.press(name)
    p.until("Leave voice", 30)
    p.until("Share your screen", 30)
    time.sleep(2)


def window(p, title, color, x, y, columns=70, rows=26, writes=None):
    """A window to share: all of one color, or with what `writes` (a shell script) puts on it."""
    p.start("window", "xterm", "-T", title, "-n", title, "-bg", color, "-fg", "white" if writes else color,
            "-cr", color, "-b", "0", "+sb", "-geometry", f"{columns}x{rows}+{x}+{y}",
            "-xrm", "XTerm*allowTitleOps: false", "-e", "sh", "-c", writes or "sleep 100000")
    time.sleep(1)


def share(p, title=None):
    """That window, or the whole screen."""
    p.key("ctrl+shift+s")
    p.until("What to share")
    if title:
        p.press("Windows")
        p.press(title)
    p.press("Share")
    p.until("Stop sharing", 20)


def stop_sharing(p):
    p.key("ctrl+shift+s")
    p.until("Share your screen")


def switch(p, title):
    p.key("ctrl+shift+o")
    p.until("Switch what you share")
    p.press("Windows")
    p.press(title)
    p.press("Switch")


def watch(p):
    if not p.there("Watch"):  # a very small tile
        p.press("open its menu")
    p.press("Watch")


# ---- what they hear and see

def heard(speaker, listener, seconds=8):
    """Only one speaks: the other hears that very voice, and the speaker doesn't hear their own."""
    listener.speak(False)
    speaker.speak(True)
    time.sleep(seconds + 2)
    said, came = speaker.tail(speaker.said_file, seconds), listener.tail(listener.heard_file, seconds)
    alike, late = likeness(said, came)
    level, back = listener.hears(seconds), speaker.hears(seconds)
    speaker.speak(False)
    say = (f"{listener.who} hears {speaker.who} at {level} dB, {alike} alike, about {late} ms later; "
           f"{speaker.who} hears {back} dB back")
    assert level > -50 and alike > 0.6, say
    assert back < -60, "their own voice comes back: " + say
    return say


def both_hear(a, b):
    return heard(a, b) + " | " + heard(b, a)


def sees(person, color, seconds=20, least=1.0):
    end = time.time() + seconds
    now = {}
    while time.time() < end:
        now = person.colors()
        if now[color] >= least:
            return now
        time.sleep(0.5)
    raise AssertionError(f"{person.who} doesn't see {color} within {seconds} s: {now}")


def all_of_it(person, color, shape, left=SIDEBAR, seconds=10):
    """All of the window it shows is seen: the picture has the window's shape. Where it is."""
    end = time.time() + seconds
    while True:
        px = person.grab()
        # Beside the sidebar, where the call's box may have a small one of its own.
        at = patch(px, color, (left, 0, px.shape[1], px.shape[0]))
        if at:
            wide, high = at[2] - at[0], at[3] - at[1]
            if abs(wide / high / (shape[0] / shape[1]) - 1) < 0.06:
                return f"{wide}x{high} of a window of {shape[0]}x{shape[1]}"
        assert time.time() < end, f"a part of the {shape[0]}x{shape[1]} window is cut off: it's seen at {at}"
        time.sleep(0.5)


def whole_everywhere(p, color, shape):
    """As a tile, made large, and with nothing else in the window."""
    said = ["a tile: " + all_of_it(p, color, shape)]
    p.press("enlarge")
    p.until("Only the picture")
    said.append("large: " + all_of_it(p, color, shape))
    p.picture("large")
    p.press("Only the picture")
    p.until("Show everything")
    # Its bar lies on the picture's lower edge until the mouse rests.
    time.sleep(5)
    said.append("alone: " + all_of_it(p, color, shape, left=0))
    p.picture("alone")
    p.press("Show everything")
    p.until("Only the picture")
    p.key("Escape")
    p.until("enlarge")
    return "; ".join(said)


def sees_neither(person, seconds):
    end = time.time() + seconds
    while True:
        now = person.colors()
        assert max(now.values()) < 0.3, f"{person.who} sees it: {now}"
        if time.time() > end:
            return now
        time.sleep(0.4)
