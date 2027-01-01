"""What each app asks the media server for: it listens between them.

Only what says which pictures are wanted is read, and nothing is changed. Sound and pictures
themselves don't pass here.
"""
import base64
import json
import re
import socket
import threading
import time

AT, TO = 17900, 17890
# LiveKit's SignalRequest and SignalResponse, by their fields' numbers.
SUBSCRIPTION, TRACK_SETTING = 6, 7
JOIN, UPDATE = 1, 5


def fields(data):
    """A protobuf message's fields, as (number, value): a number, or bytes."""
    at = 0

    def number():
        nonlocal at
        value = shift = 0
        while True:
            byte = data[at]
            at += 1
            value |= (byte & 127) << shift
            shift += 7
            if byte < 128:
                return value
    while at < len(data):
        key = number()
        kind = key & 7
        if kind == 0:
            yield key >> 3, number()
            continue
        size = {1: 8, 5: 4}.get(kind) or number()
        yield key >> 3, data[at:at + size]
        at += size


class Messages:
    """A WebSocket's messages, out of the bytes that pass."""

    def __init__(self):
        self.bytes, self.whole = b"", b""

    def feed(self, more):
        self.bytes += more
        while len(self.bytes) >= 2:
            first, second = self.bytes[:2]
            size, at = second & 127, 2
            if size >= 126:
                wide = 2 if size == 126 else 8
                if len(self.bytes) < at + wide:
                    return
                size, at = int.from_bytes(self.bytes[at:at + wide], "big"), at + wide
            mask = b""
            if second & 128:
                mask, at = self.bytes[at:at + 4], at + 4
            if len(self.bytes) < at + size or (second & 128 and len(mask) < 4):
                return
            body, self.bytes = self.bytes[at:at + size], self.bytes[at + size:]
            if mask:
                body = bytes(b ^ mask[i % 4] for i, b in enumerate(body))
            if first & 15 >= 8:  # ping, pong, close
                continue
            self.whole += body
            if first & 128:
                yield self.whole
                self.whole = b""


class Asked:
    def __init__(self):
        self.lock = threading.Lock()
        # Of (who asks, track): whether they have it at all, and how they want it.
        self.has, self.wants = {}, {}
        # Whose each track is, and which there are.
        self.tracks = {}
        # Who asks for which cameras, each time that changed: (when, who, cameras).
        self.changes = []
        self.faults = []
        door = socket.create_server(("127.0.0.1", AT))
        threading.Thread(target=self.serve, args=(door,), daemon=True).start()

    def serve(self, door):
        while True:
            app, _ = door.accept()
            threading.Thread(target=self.pass_on, args=(app,), daemon=True).start()

    def pass_on(self, app):
        media = socket.create_connection(("127.0.0.1", TO))
        head = b""
        while b"\r\n\r\n" not in head:
            more = app.recv(65536)
            if not more:
                return
            head += more
        media.sendall(head)
        # The pass says who it is.
        said = re.search(rb"eyJ[\w-]+\.([\w-]+)\.", head)
        who = json.loads(base64.urlsafe_b64decode(said[1] + b"==")).get("sub") if said else None
        listens = who and b"upgrade: websocket" in head.lower()
        if listens:
            with self.lock:
                self.has = {k: v for k, v in self.has.items() if k[0] != who}
                self.wants = {k: v for k, v in self.wants.items() if k[0] != who}
        for source, to, read in ((app, media, self.asks), (media, app, self.answers)):
            threading.Thread(target=self.copy, args=(source, to, who if listens else None, read), daemon=True).start()

    def copy(self, source, to, who, read):
        messages, begun = Messages(), read == self.asks
        first = b""
        while True:
            try:
                data = source.recv(65536)
                to.sendall(data)
            except OSError:
                data = b""
            if not data:
                for end in (source, to):
                    try:
                        end.shutdown(socket.SHUT_RDWR)
                    except OSError:
                        pass
                return
            if not who:
                continue
            if not begun:  # the answer's own head
                first += data
                if b"\r\n\r\n" not in first:
                    continue
                data, begun = first.split(b"\r\n\r\n", 1)[1], True
            try:
                for message in messages.feed(data):
                    with self.lock:
                        read(who, message)
                        self.note(who)
            except Exception as e:
                self.faults.append(f"{type(e).__name__}: {e}")
                who = None

    def asks(self, who, message):
        for number, body in fields(message):
            if number == SUBSCRIPTION:
                said = list(fields(body))
                on = any(n == 2 and v for n, v in said)
                sids = [v for n, v in said if n == 1]
                sids += [v for n, one in said if n == 3 for m, v in fields(one) if m == 2]
                for sid in sids:
                    self.has[who, sid.decode()] = on
            elif number == TRACK_SETTING:
                said = list(fields(body))
                how = {n: v for n, v in said if n in (3, 5, 6)}
                for sid in (v for n, v in said if n == 1):
                    self.wants[who, sid.decode()] = (not how.get(3), how.get(5, 0), how.get(6, 0))

    def answers(self, who, message):
        for number, body in fields(message):
            people = {JOIN: 3, UPDATE: 1}.get(number)
            for one in (v for n, v in fields(body) if n == people) if people else ():
                said = list(fields(one))
                whose = next(v for n, v in said if n == 2).decode()
                there = {next(v for n, v in fields(track) if n == 1).decode() for m, track in said if m == 4}
                self.tracks = {sid: by for sid, by in self.tracks.items() if by != whose}
                self.tracks.update(dict.fromkeys(there, whose))

    def cameras(self, who):
        """Whose cameras they have sent to them now, and how large: (whose, width, height)."""
        found = []
        for (asker, sid), on in self.has.items():
            # LiveKit's own names: TR_VC is a camera, TR_VS a screen.
            if asker == who and on and sid.startswith("TR_VC") and sid in self.tracks:
                wanted, wide, high = self.wants.get((who, sid), (True, 0, 0))
                if wanted:
                    found.append((self.tracks[sid], wide, high))
        return sorted(found)

    def note(self, _):
        # What one hears of may change what another's list means: all are looked at.
        for who in {asker for asker, _ in self.has}:
            now = self.cameras(who)
            last = next((c for _, by, c in reversed(self.changes) if by == who), [])
            if now != last:
                self.changes.append((time.time(), who, now))

    def now(self, who):
        assert not self.faults, f"what's asked for can't be read: {self.faults[0]}"
        with self.lock:
            return self.cameras(who)

    def since(self, who, when):
        """Each change since then, with what was asked for before it: (when, cameras)."""
        with self.lock:
            mine = [(at, cameras) for at, by, cameras in self.changes if by == who]
        before = [one for one in mine if one[0] <= when][-1:]
        return [(when, cameras) for _, cameras in before] + [one for one in mine if one[0] > when]
