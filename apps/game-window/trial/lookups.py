"""Hears which names this computer looks up, whoever asks: what leaves its network cards is
written down, on Windows by pktmon and on a Mac by tcpdump, both the system's own. They need an
administrator, which GitHub's runners are. Elsewhere nobody listens, and nobody is asked for a
password.

Hearing nothing proves nothing by itself. So the trial looks up names of its own around each
round, and a round counts as listened to only if those were heard.

A name alone can carry a secret out, past every proxy: it goes to whoever runs the name's domain.
"""

import secrets
import socket
import subprocess
import sys
import threading

# tcpdump runs as the administrator, whom this program can't stop. So it ends as its input does,
# also if the trial breaks off.
TCPDUMP = 'tcpdump -n -U -w - "port 53 or port 5353" & read -r _; sleep 1; kill $!; wait'


class Lookups:
    """While it's open, what leaves is written down. Then `heard` says which names were in it."""

    def __init__(self, scratch):
        self._scratch, self._stop, self._left = scratch, None, b""
        self.why = "nobody can listen to the network here"

    def __enter__(self):
        listen = {"win32": self._pktmon, "darwin": self._tcpdump}.get(sys.platform)
        self._stop = listen and listen()
        return self

    def __exit__(self, *_):
        if self._stop:
            self._left = (self._stop() or b"").lower()
            self.why = f"the trial's own names weren't heard, only {len(self._left)} bytes"

    def mark(self):
        """Looks a name up that can only be this one, and returns it."""
        name = f"{secrets.token_hex(8)}.example"
        if self._stop:
            try:
                socket.getaddrinfo(name, 80)
            except OSError:
                pass  # It exists nowhere: asking is all it's for.
        return name

    def heard(self, names, marks):
        """Those of `names` that were looked up; None if it wasn't listening at the `marks`. The
        first part of a name is enough: it's random, and stands in a look-up as it is. Nothing
        else that was heard is told: the log may be public, and it's none of our business."""
        def there(name):
            return name.split(".")[0].encode() in self._left

        return [name for name in names if there(name)] if all(map(there, marks)) else None

    # Each starts to listen and returns what ends that and gives all that was heard; or None.

    def _pktmon(self):
        def run(*words):
            try:
                return subprocess.run(["pktmon", *map(str, words)], capture_output=True, timeout=60).returncode == 0
            except (OSError, subprocess.TimeoutExpired):
                return False

        events, packets = self._scratch / "lookups.etl", self._scratch / "lookups.pcapng"
        events.unlink(missing_ok=True)
        packets.unlink(missing_ok=True)

        def stop():
            if run("stop") and run("etl2pcap", events, "--out", packets):
                return packets.read_bytes()

        # Network cards only: on its way to our own proxy a name hasn't left.
        return stop if run("start", "--capture", "--comp", "nics", "--pkt-size", 256, "--file-name", events) else None

    def _tcpdump(self):
        packets = self._scratch / "lookups.pcap"
        with open(packets, "wb") as to:
            # -n: never asks for a password, it fails instead.
            hearing = subprocess.Popen(["sudo", "-n", "sh", "-c", TCPDUMP], stdin=subprocess.PIPE, stdout=to, stderr=subprocess.PIPE)

        def stop():
            hearing.communicate()
            return packets.read_bytes()

        # It says so once it listens. Before that a name could slip by.
        patience = threading.Timer(10, hearing.stdin.close)
        patience.start()
        listens = any(b"listening on" in line for line in hearing.stderr)
        patience.cancel()
        if listens:
            return stop
        # It said all it had to say, so it's over.
        hearing.stdin.close()
        hearing.stderr.close()
        hearing.wait()
        return None
