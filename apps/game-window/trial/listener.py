"""What the trial listens with: one port for each way out.

Everything is on this computer. A port names the way that reached it, and a connection counts as
arrived even if nothing readable follows.
"""

import json
import random
import selectors
import socket
import threading


class Listener:
    """One TCP and one UDP port for each name, on 127.0.0.1 and ::1."""

    def __init__(self, names):
        self.ports, self.arrived, self._pick = {}, {}, selectors.DefaultSelector()
        for name in names:
            self.ports[name] = self._open(name)
        threading.Thread(target=self._run, daemon=True).start()

    def _open(self, name):
        """The same free port three times over. One of them may be taken, so it tries again.

        Anywhere in a wide range, and not where the system says: Windows gives out one after the
        other, and keeps whole blocks of a hundred for itself, for TCP and UDP not the same ones."""
        why = {}
        for _ in range(200):
            port = random.randrange(20000, 60000)
            try:
                return self._open_once(name, port)
            except OSError as e:
                why[f"{e}"] = port
        raise OSError(f"no free port for {name}: {why}")

    def _open_once(self, name, port):
        opened = []
        try:
            for kind, family, how, host in (
                    ("tcp", socket.AF_INET, socket.SOCK_STREAM, "127.0.0.1"),
                    ("tcp", socket.AF_INET6, socket.SOCK_STREAM, "::1"),
                    ("udp", socket.AF_INET, socket.SOCK_DGRAM, "127.0.0.1")):
                sock = socket.socket(family, how)
                opened.append((kind, sock))
                sock.bind((host, port))
                if kind == "tcp":
                    sock.listen(64)
        except OSError:
            for _, sock in opened:
                sock.close()
            raise
        for kind, sock in opened:
            sock.setblocking(False)
            self._pick.register(sock, selectors.EVENT_READ, (kind, name))
        return port

    def _run(self):
        while True:
            for key, _ in self._pick.select():
                (kind, name, *when), sock = key.data, key.fileobj
                try:
                    if kind == "udp":
                        self._note(name, "udp", sock.recvfrom(2048)[0])
                    elif kind == "tcp":
                        client, _ = sock.accept()
                        client.setblocking(False)
                        # What a connection says or its end belongs to the run that opened it,
                        # even if that run is over by then.
                        when = self.arrived
                        self._note(name, "tcp", b"", when)
                        self._pick.register(client, selectors.EVENT_READ, ("client", name, when))
                    else:
                        data = sock.recv(4096)
                        self._note(name, "data", data, *when)
                        if data[:4] in (b"GET ", b"POST", b"HEAD", b"OPTI"):
                            sock.sendall(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\n"
                                         b"Content-Type: text/plain\r\nContent-Length: 2\r\n"
                                         b"Connection: close\r\n\r\nok")
                        self._pick.unregister(sock)
                        sock.close()
                except OSError:
                    if kind == "client":
                        self._pick.unregister(sock)
                        sock.close()

    def _note(self, name, kind, data, when=None):
        first = data[:40].split(b"\r\n")[0].decode("latin1") if data[:1].isalpha() else data[:4].hex()
        (self.arrived if when is None else when).setdefault(name, []).append(f"{kind} {first}".strip())

    def take(self):
        """What arrived since the last question."""
        arrived, self.arrived = self.arrived, {}
        return arrived


def config_js(config):
    return f"window.TARGETS = {json.dumps(config)};\n".encode()
