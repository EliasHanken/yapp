"""Starts the game window the way the app does, and listens to it."""

import json
import os
import pathlib
import secrets
import signal
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent.parent
PROGRAM = HERE.parent.parent / "target" / "debug" / ("yapp-game.exe" if os.name == "nt" else "yapp-game")
# What a system needs to open a window at all. Nothing of ours, so no secret can be in it.
KEEP = {"linux": ["DISPLAY", "HOME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "PATH"],
        "win32": ["SYSTEMROOT", "LOCALAPPDATA", "APPDATA", "USERPROFILE", "TEMP", "TMP", "PROGRAMFILES",
                  "PROGRAMFILES(X86)", "PROGRAMDATA", "PATH",
                  # Which WebView2 to attack (web_view.ps1). The app never hands this on.
                  "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER"]}.get(sys.platform, ["HOME", "TMPDIR"])


def pack(folder, scratch):
    """The folder as a package: (its bytes, its digest)."""
    file = scratch / f"{secrets.token_hex(8)}.game"
    done = subprocess.run([str(PROGRAM), "pack", str(folder), str(file)], capture_output=True, text=True, check=True, timeout=30)
    return file.read_bytes(), done.stdout.strip()


def environment(**more):
    # YAPP_DISPLAY=<n>, as for the app: every window of the trial opens on that display, or not at all.
    display = {"TRIAL_DISPLAY": os.environ["YAPP_DISPLAY"]} if os.environ.get("YAPP_DISPLAY") else {}
    return {**{k: os.environ[k] for k in KEEP if k in os.environ}, **display, **{k: str(v) for k, v in more.items()}}


def forget(store, stores):
    """What the window's program says to "delete what this game kept"."""
    start = json.dumps({"forget": {"store": store, "stores": str(stores)}})
    return subprocess.run([str(PROGRAM)], input=start + "\n", capture_output=True, text=True, timeout=30,
                          env=environment()).stdout.strip()


def dialogs():
    """Windows' own dialogs on the screen now, a file picker's too. Nothing elsewhere: a Mac's
    window refuses the picker itself and goes on answering."""
    return {window for window, kind in shown().items() if kind == "#32770"}


def shown():
    """Every window on Windows' screen now that isn't in another one: its number and its kind."""
    found = {}
    if sys.platform != "win32":
        return found
    import ctypes
    from ctypes import wintypes

    user = ctypes.windll.user32

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def look(window, _):
        name = ctypes.create_unicode_buffer(32)
        user.GetClassNameW(wintypes.HWND(window), name, 32)
        if user.IsWindowVisible(wintypes.HWND(window)):
            found[window] = name.value
        return True

    user.EnumWindows(look, 0)
    return found


def front():
    """The window in front on Windows, which has the keys: its number, its kind and its process."""
    import ctypes
    from ctypes import wintypes

    user, its = ctypes.WinDLL("user32"), wintypes.DWORD()
    user.GetForegroundWindow.restype = wintypes.HWND
    user.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    window = user.GetForegroundWindow()
    user.GetWindowThreadProcessId(window, ctypes.byref(its))
    return window, shown().get(window), its.value


def close(window):
    """Asks this window to close, as its button does."""
    import ctypes
    from ctypes import wintypes

    ctypes.windll.user32.PostMessageW(wintypes.HWND(window), 0x10, 0, 0)


def strike(*keys):
    """Presses these keys together, as a person does: whatever window is in front gets them."""
    import ctypes

    for up, those in ((0, keys), (2, reversed(keys))):
        for key in those:
            ctypes.windll.user32.keybd_event(key, 0, up, 0)


class GameWindow:
    # The place in the app its games open in, for run.py --inside; else each has its own window.
    INSIDE = None

    def __init__(self, package, digest, store, stores, name="Trial", size=None, inside=None, web_views=None, **limits):
        inside = inside or self.INSIDE
        if inside:
            # Also where nobody has looked yet: the walls are tried there before anybody does.
            limits.setdefault("TRIAL_ANY_SYSTEM", "true")
        # Only a page that has loaded counts as opened: the parts about one that never does say so.
        limits.setdefault("TRIAL_TO_LOAD", 60000)
        self.lines, self.pictures, self._new, self._asked = [], [], threading.Condition(), 0
        self.began = time.perf_counter()
        self.process = subprocess.Popen([str(PROGRAM)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=subprocess.PIPE, env=environment(**limits))
        self.errors = []
        threading.Thread(target=self._read, daemon=True).start()
        self._logged = threading.Thread(target=lambda: self.errors.extend(self.process.stderr), daemon=True)
        self._logged.start()
        play = {"size": size or len(package), "digest": digest, "name": name, "store": store, "stores": str(stores)}
        # The one that is here is let in, whichever it is: whether it holds is what's asked.
        play["web_views"] = list(range(1, 1000)) if web_views is None else web_views
        start = {"play": {**play, "inside": inside} if inside else play}
        self._send(json.dumps(start).encode() + b"\n" + package)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.leave()

    def _read(self):
        for raw in self.process.stdout:
            at = (time.perf_counter() - self.began) * 1000
            with self._new:
                text = raw.decode("utf-8", "replace").rstrip("\r\n")
                if text.startswith("picture "):
                    # Whoever knows it can show the picture: it's in no log, not in this one either.
                    text, number = text.split(" ", 1)
                    self.pictures.append(number)
                self.lines.append((at, text.removeprefix("trial ")))
                self._new.notify_all()
        with self._new:
            self.lines.append(((time.perf_counter() - self.began) * 1000, "gone"))
            self._new.notify_all()

    def _send(self, sent):
        try:
            self.process.stdin.write(sent)
            self.process.stdin.flush()
        except (OSError, ValueError):
            pass  # It ended; its last line says why.

    def tell(self, text):
        self._send((text + "\n").encode())

    def wait(self, start, seconds=60):
        """The first line that begins with `start`: (milliseconds since the start, the rest)."""
        end = time.perf_counter() + seconds
        with self._new:
            while True:
                for at, line in self.lines:
                    if line == start or line.startswith(start + " "):
                        return at, line[len(start) + 1:]
                if any(line == "gone" for _, line in self.lines) or time.perf_counter() > end:
                    return None
                self._new.wait(0.2)

    def page(self, **said):
        """What the app says to a page inside it."""
        self.tell("page " + json.dumps(said))

    def all(self, start):
        with self._new:
            return [line[len(start) + 1:] for _, line in self.lines if line.startswith(start + " ")]

    def run(self, script, seconds=30):
        """Runs a script in the page, as if somebody had pressed something."""
        self._asked += 1
        self.tell(f"run {self._asked} {script}")
        answer = self.wait(f"answer {self._asked}", seconds)
        if answer is None:
            return None
        text = answer[1]
        # wry hands text back in quotes on Linux and Windows.
        return json.loads(text) if text.startswith('"') and text.endswith('"') else text

    def press(self, script):
        """Runs a script in the page as if somebody had just pressed something. Only where the
        browser itself says that it ran nothing, it's tried again. Whether it ran."""
        for _ in range(3):
            self._asked += 1
            self.tell(f"pressed {self._asked} {script}")
            answer = self.wait(f"pressed {self._asked}", 15)
            if answer is None or answer[1] == "true":
                break
            time.sleep(1)
        return bool(answer) and answer[1] == "true"

    def in_front(self):
        """Whether the keys go to this window, on Windows."""
        return front()[2] == self.process.pid

    def value(self, script):
        text = self.run(script)
        try:
            return json.loads(text)
        except (TypeError, ValueError):
            return text

    def ask(self, word):
        """What the window's program says to one word, once it does."""
        said = len(self.all(word))
        self.tell(word)
        end = time.perf_counter() + 15
        while time.perf_counter() < end:
            if len(self.all(word)) > said:
                return json.loads(self.all(word)[-1])
            time.sleep(0.02)

    def said(self, word):
        """How often it said just this."""
        with self._new:
            return sum(line == word for _, line in self.lines)

    def size(self):
        """The bytes of the window's own process, and of the page's."""
        self.tell("size")
        answer = self.wait("size", 15)
        return answer and list(map(int, answer[1].split()))

    def bar(self):
        """Our bar over the page as it is on the screen: its own colour, those along the first
        letters and those at both ends, as far as they're on the screen. None if there is no bar to be seen."""
        import ctypes
        from ctypes import wintypes

        user, gdi = ctypes.WinDLL("user32"), ctypes.WinDLL("gdi32")
        user.FindWindowExW.argtypes = [wintypes.HWND, wintypes.HWND, wintypes.LPCWSTR, wintypes.LPCWSTR]
        user.FindWindowExW.restype = user.GetDC.restype = wintypes.HWND
        user.GetDC.argtypes = user.IsWindowVisible.argtypes = [wintypes.HWND]
        user.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
        user.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
        user.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
        gdi.GetPixel.argtypes, gdi.GetPixel.restype = [wintypes.HDC, ctypes.c_int, ctypes.c_int], wintypes.DWORD
        found = []

        @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        def look(window, _):
            its = wintypes.DWORD()
            user.GetWindowThreadProcessId(window, ctypes.byref(its))
            bar = its.value == self.process.pid and user.FindWindowExW(window, None, "YappGameBar", None)
            if bar and user.IsWindowVisible(bar):
                found.append(bar)
            return True

        user.EnumWindows(look, 0)
        if not found:
            return None
        at = wintypes.RECT()
        user.GetWindowRect(found[0], ctypes.byref(at))
        middle, screen = (at.top + at.bottom) // 2, user.GetDC(None)
        try:
            letters = [gdi.GetPixel(screen, at.left + x, middle) for x in range(16, 136, 2)]
            ends = [gdi.GetPixel(screen, x, middle) for x in (at.left + 4, at.right - 4)]
            ends = [end for end in ends if end != 0xFFFFFFFF]
        finally:
            user.ReleaseDC(None, screen)
        return user.GetSysColor(15), letters, ends

    def ending(self):
        """How its program ended, and what it wrote to its log."""
        try:
            code = self.process.wait(1)
        except subprocess.TimeoutExpired:
            how = "still running"
        else:
            how = signal.Signals(-code).name if code < 0 else f"exit code {code}"
        self._logged.join(1)
        log = b"".join(self.errors).decode("utf-8", "replace").splitlines()
        return " | ".join([how, *(line for line in log if "never for a release" not in line)][:12])

    def leave(self):
        self.tell("leave")
        try:
            self.process.wait(5)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        try:
            self.process.stdin.close()
        except OSError:
            pass  # What it never read is dropped with it.
