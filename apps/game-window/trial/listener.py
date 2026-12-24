"""What the trial listens with: one port for each way out.

Everything is on this computer. A port names the way that reached it, and a connection counts as
arrived even if nothing readable follows.
"""

import json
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
        """The same free port three times over. One of them may be taken, so it tries again."""
        for _ in range(20):
            try:
                return self._open_once(name)
            except OSError:
                continue
        raise OSError("no free port")

    def _open_once(self, name):
        port, opened = 0, []
        for family, host in ((socket.AF_INET, "127.0.0.1"), (socket.AF_INET6, "::1")):
            tcp = socket.socket(family, socket.SOCK_STREAM)
            tcp.bind((host, port))
            port = tcp.getsockname()[1]
            tcp.listen(64)
            opened.append(("tcp", tcp))
        udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        udp.bind(("127.0.0.1", port))
        for kind, sock in [*opened, ("udp", udp)]:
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
