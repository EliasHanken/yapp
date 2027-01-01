"""The people on one Linux machine: each has a screen, a microphone, speakers and a home of their own."""
import os
import re
import signal
import subprocess
import time
from pathlib import Path

import numpy as np

HERE = Path(__file__).parent
RATE = 16000


def pure(px, color):
    """Which pixels are the red, the green or the blue that nothing in YAPP has."""
    at = {"red": 0, "green": 1, "blue": 2}[color]
    others = [i for i in range(3) if i != at]
    return (px[..., at] > 180) & (px[..., others[0]] < 45) & (px[..., others[1]] < 45)


def patch(px, color, within):
    """Where `color` is within that part of the window: left, top, right, bottom, or nothing."""
    left, top, right, bottom = within
    mask = pure(px[top:bottom, left:right], color)
    across, down = np.flatnonzero(mask.sum(0) > 10), np.flatnonzero(mask.sum(1) > 10)
    if not len(across) or not len(down):
        return None
    return left + int(across[0]), top + int(down[0]), left + int(across[-1]) + 1, top + int(down[-1]) + 1


def run(*args, env=None, check=True):
    return subprocess.run(args, env=env, check=check, capture_output=True, text=True, timeout=60).stdout


class Person:
    def __init__(self, who, number, app, server, work, voice, size=(1150, 880), screen=(1700, 950),
                 also=None):
        self.who, self.app, self.server, self.size = who, app, server, size
        # What else its app is started with.
        self.also = also or {}
        self.home = work / who
        self.out = work / "out"
        self.procs = []
        self.running = None
        (self.home / "run").mkdir(parents=True, mode=0o700)
        display = f":{number}"
        self.env = {
            "PATH": os.environ["PATH"], "LANG": "C.UTF-8", "HOME": str(self.home),
            "XDG_RUNTIME_DIR": str(self.home / "run"), "DISPLAY": display, "XDG_SESSION_TYPE": "x11",
            "PULSE_SERVER": f"unix:{self.home}/pulse", "NO_AT_BRIDGE": "0",
        }
        self.start("screen", "Xvfb", display, "-screen", "0", f"{screen[0]}x{screen[1]}x24", "-nolisten", "tcp")
        time.sleep(1.5)
        bus = run("dbus-daemon", "--session", "--fork", "--print-address=1", "--print-pid=1", env=self.env).split()
        self.env["DBUS_SESSION_BUS_ADDRESS"], self.bus = bus[0], int(bus[1])
        self.start("windows", "openbox")
        self.start("reader", "/usr/libexec/at-spi-bus-launcher", "--launch-immediately", "--screen-reader=1")
        time.sleep(1.5)
        self.read_aloud(True)
        # What's said into `mic` comes out of a microphone called voice; what the app plays goes to `ear`.
        self.start("sound", "pulseaudio", "-n", "--daemonize=no", "--exit-idle-time=-1", "--disallow-exit",
                   "-L", f"module-native-protocol-unix socket={self.home}/pulse auth-anonymous=1",
                   "-L", "module-null-sink sink_name=ear rate=48000", "-L", "module-null-sink sink_name=mic rate=48000",
                   "-L", "module-remap-source master=mic.monitor source_name=voice")
        time.sleep(1.5)
        run("pactl", "set-default-sink", "ear", env=self.env)
        run("pactl", "set-default-source", "voice", env=self.env)
        self.voice = voice
        self.speaking = None
        self.heard_file = self.home / "heard.raw"
        self.said_file = self.home / "said.raw"
        for source, to in (("ear.monitor", self.heard_file), ("mic.monitor", self.said_file)):
            self.start("ear" if "ear" in source else "mouth", "parec", "-d", source, "--format=s16le", f"--rate={RATE}",
                       "--channels=1", "--latency-msec=20", str(to))

    def start(self, name, *args):
        log = open(self.out / f"{self.who}-{name}.log", "ab")
        p = subprocess.Popen(args, env=self.env, stdout=log, stderr=log, start_new_session=True)
        self.procs.append(p)
        return p

    def read_aloud(self, on):
        """Whether a screen reader is on. Nothing is found by its name without one."""
        for name in ("IsEnabled", "ScreenReaderEnabled"):
            run("gdbus", "call", "--session", "--dest", "org.a11y.Bus", "--object-path", "/org/a11y/bus", "--method",
                "org.freedesktop.DBus.Properties.Set", "org.a11y.Status", name, f"<{str(on).lower()}>", env=self.env)

    # ---- the app

    def log(self):
        return (self.out / f"{self.who}-app.log").read_text(errors="replace")

    def open(self):
        env = dict(self.env, YAPP_SERVER=self.server, YAPP_DATA_DIR=str(self.home / "data"), YAPP_TOKEN_STORE="file",
                   YAPP_SOUNDS="off", RUST_BACKTRACE="1",
                   RUST_LOG="warn,gpui::window=info,yapp_gpui=info,yapp_media_livekit=info,yapp_client_core=info", **self.also)
        log = open(self.out / f"{self.who}-app.log", "ab")
        self.running = subprocess.Popen([str(self.app)], env=env, stdout=log, stderr=log, start_new_session=True)
        self.procs.append(self.running)
        for _ in range(120):
            time.sleep(0.5)
            if self.running.poll() is not None:
                raise RuntimeError(f"{self.who}'s app ended by itself ({self.running.returncode})")
            if self.window():
                break
        else:
            raise RuntimeError(f"{self.who}'s app opened no window in 60 s")
        run("wmctrl", "-i", "-r", self.window(), "-b", "remove,maximized_vert,maximized_horz", env=self.env)
        run("wmctrl", "-i", "-r", self.window(), "-e", f"0,0,0,{self.size[0]},{self.size[1]}", env=self.env)
        time.sleep(1.5)

    def window(self):
        for line in run("wmctrl", "-l", "-p", env=self.env, check=False).splitlines():
            # Known by its process: its title may be empty.
            part = line.split(None, 4)
            if self.running and part[2] == str(self.running.pid) and "kettle" not in line:
                return part[0]
        return None

    def front(self):
        window = self.window()
        run("wmctrl", "-i", "-a", window, env=self.env)
        time.sleep(0.2)
        has = run("xdotool", "getwindowfocus", env=self.env, check=False).strip()
        if has != str(int(window, 16)):
            print(f"  ({self.who}: the keys were with {has}, not {int(window, 16)})", flush=True)
            run("xdotool", "windowfocus", "--sync", str(int(window, 16)), env=self.env, check=False)

    def close(self):
        """As somebody does who closes the window; false if the app goes on."""
        run("wmctrl", "-i", "-c", self.window(), env=self.env)
        try:
            self.running.wait(20)
            return True
        except subprocess.TimeoutExpired:
            return False

    def key(self, *keys):
        self.front()
        for one in keys:
            run("xdotool", "key", "--clearmodifiers", one, env=self.env)
            time.sleep(0.4)

    def type(self, text):
        run("xdotool", "type", "--delay", "40", text, env=self.env)
        time.sleep(0.4)

    def ax(self, *args, check=True):
        return subprocess.run(["/usr/bin/python3", str(HERE / "ax.py"), *args], env=self.env, check=check,
                              capture_output=True, text=True, timeout=60)

    def there(self, name):
        return self.ax("there", name, check=False).returncode == 0

    def until(self, name, seconds=20):
        end = time.time() + seconds
        while time.time() < end:
            if self.there(name):
                return True
            time.sleep(0.4)
        raise RuntimeError(f"{self.who} doesn't see {name!r} after {seconds} s")

    def place(self, name, last=False):
        """Where that is in the window: x, y, width, height."""
        found = self.ax("find-last" if last else "find", name, check=False)
        if found.returncode:
            raise RuntimeError(f"{self.who}: {found.stderr.strip()[-200:]}")
        return tuple(map(int, found.stdout.split()))

    def press(self, name, last=False):
        self.front()
        x, y, w, h = self.place(name, last)
        self.click(x + w // 2, y + h // 2)

    def inside(self):
        """Where the window's inside begins on the screen, and how large it is."""
        # (xdotool's own answer counts a title bar twice.)
        info = run("xwininfo", "-id", self.window(), env=self.env)
        return tuple(int(re.search(rf"{what}:\s+(-?\d+)", info)[1])
                     for what in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height"))

    def point(self, x, y):
        left, top, _, _ = self.inside()
        run("xdotool", "mousemove", str(left + x), str(top + y), env=self.env)
        time.sleep(0.3)

    def click(self, x, y):
        self.point(x, y)
        run("xdotool", "click", "1", env=self.env)
        time.sleep(0.8)

    def scroll(self, x, y, notches):
        """The wheel there: up, or down with fewer than none."""
        self.point(x, y)
        run("xdotool", "click", "--repeat", str(abs(notches)), "--delay", "60", "4" if notches > 0 else "5", env=self.env)
        time.sleep(1)

    def names(self, to):
        (self.out / f"{self.who}-{to}.names.txt").write_text(self.ax("names", check=False).stdout)

    def picture(self, name):
        path = self.out / f"{name}-{self.who}.png"
        run("import", "-window", "root", str(path), env=self.env)
        return path

    def grab(self):
        """The window's inside as it looks now: rows of pixels of red, green and blue."""
        raw = subprocess.run(["import", "-window", self.window(), "-depth", "8", "rgb:-"], env=self.env, check=True,
                             capture_output=True, timeout=60).stdout
        _, _, width, height = self.inside()
        return np.frombuffer(raw, np.uint8).reshape(height, width, 3).astype(int)

    def colors(self):
        """How much of the YAPP window is the red and the blue that only the shared windows have."""
        px = self.grab()
        return {color: round(100 * pure(px, color).mean(), 2) for color in ("red", "blue")}

    # ---- the processor

    def used(self):
        """The processor time the app has used, in seconds: all of it, and what went into drawing in software."""
        tick = os.sysconf("SC_CLK_TCK")

        def of(stat):
            name, rest = stat.read_text().split("(", 1)[1].rsplit(")", 1)
            part = rest.split()
            return name, (int(part[11]) + int(part[12])) / tick
        here = Path(f"/proc/{self.running.pid}")
        drawing = 0.0
        for task in (here / "task").iterdir():
            try:
                name, seconds = of(task / "stat")
            except FileNotFoundError:  # it has just ended
                continue
            if name.startswith("llvmpipe"):
                drawing += seconds
        return of(here / "stat")[1], drawing

    # ---- sound

    def speak(self, on=True):
        if self.speaking:
            os.killpg(self.speaking.pid, signal.SIGTERM)
            self.speaking.wait()
            self.speaking = None
        if on:
            self.speaking = self.start("voice", "sh", "-c", f'while :; do paplay -d mic "{self.voice}"; done')

    @staticmethod
    def level(samples):
        if len(samples) == 0:
            return -120.0
        return round(20 * np.log10(np.sqrt(np.mean((samples / 32768.0) ** 2)) + 1e-6), 1)

    @staticmethod
    def tail(path, seconds):
        data = np.fromfile(path, np.int16)
        return data[-int(seconds * RATE):].astype(float)

    def hears(self, seconds):
        """The level of what the app played in the last seconds, in dB below full."""
        return self.level(self.tail(self.heard_file, seconds))

    def stop(self):
        self.speak(False)
        for p in reversed(self.procs):
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        os.kill(self.bus, signal.SIGTERM)


def likeness(said, heard):
    """How alike the loudness of what one said and the other heard goes up and down (1 = the same), and how much later it
    comes, looking up to 1.5 s back."""
    def shape(x):
        step = RATE // 50
        x = x[: len(x) // step * step].reshape(-1, step)
        return np.log10(np.sqrt((x ** 2).mean(1)) + 30)
    a, b = shape(said), shape(heard)
    n = min(len(a), len(b))
    a, b = a[-n:], b[-n:]
    best = (0.0, 0)
    for lag in range(0, 75):
        x, y = a[: n - lag], b[lag:]
        if x.std() < 1e-6 or y.std() < 1e-6:
            continue
        c = float(np.corrcoef(x, y)[0, 1])
        if c > best[0]:
            best = (c, lag * 20)
    return round(best[0], 2), best[1]
