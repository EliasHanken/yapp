#!/usr/bin/env python3
"""Bad internet, for practice: stands between an app and a YAPP server with its LiveKit on this
machine, and passes everything on late, unevenly, not all of it, or not at all.

usage: relay.py <port> <to> <file>

The app uses the server at <port>. What it says goes to <to>, and the three ports after each
belong to LiveKit: its signalling, its sound over TCP and over UDP. The addresses the server
and LiveKit name on the way are changed to ours, so both ports have as many digits.

<file> says how the internet is, read again whenever it changes, for each way:

    <loss, 0 to 1> <ms of delay> <ms more at most> [gone | anew]

    gone       nothing gets through, and nobody is told, until the file says something else
    anew       as after a router that started anew: the connections there were never work
               again and nobody is told, new ones do

What a lost packet does to a TCP connection is made up here, as this only sees its bytes: what
was in it comes a round trip and 200 ms later, and what's behind it waits. After a time
without internet it comes when it would next have been sent again, twice as long each time.
"""

import asyncio
import random
import re
import sys
from pathlib import Path

OURS, THEIRS, FILE = int(sys.argv[1]), int(sys.argv[2]), Path(sys.argv[3])
assert len(str(OURS + 3)) == len(str(THEIRS + 3)), "as many digits"
RESEND = 0.2  # seconds until TCP first sends again what nobody confirmed

# "127.0.0.1:7326" in an address, "127.0.0.1 7328" where a call may find LiveKit.
NAMED = re.compile(rb"(127\.0\.0\.1[: ])(%s)\b" % b"|".join(
    str(THEIRS + n).encode() for n in range(4)))


def ours(data):
    return NAMED.sub(lambda m: m[1] + str(int(m[2]) - THEIRS + OURS).encode(), data)


class Internet:
    """How it is now."""

    def __init__(self):
        self.loss, self.delay, self.uneven, self.gone = 0.0, 0.0, 0.0, False
        self.life = 0  # connections from before the last "anew" are dead
        self.back = None
        self.read = None

    async def follow(self):
        while True:
            said = FILE.read_text().split()
            if said and said != self.read:
                self.read = said
                self.loss = float(said[0])
                self.delay, self.uneven = float(said[1]) / 1000, float(said[2]) / 1000
                self.gone = said[3:] == ["gone"]
                self.life += said[3:] == ["anew"]
                self.back.clear() if self.gone else self.back.set()
            await asyncio.sleep(0.01)

    def takes(self):
        return self.delay + random.uniform(0, self.uneven)


net = Internet()
now = lambda: asyncio.get_running_loop().time()


async def pass_on(reader, writer, life, change):
    """One way of a TCP connection."""
    line = asyncio.Queue()

    async def send():
        while (item := await line.get()) is not None:
            at, sent, data = item
            await asyncio.sleep(at - now())
            wait = RESEND
            while net.gone:
                await net.back.wait()
                # The next time it's sent again, counted from the first.
                while sent + wait < now():
                    wait = wait * 2 + RESEND
                await asyncio.sleep(sent + wait - now())
            if life != net.life:
                await asyncio.Event().wait()
            writer.write(change(data))
            await writer.drain()
        writer.close()

    sending = asyncio.create_task(send())
    due = 0.0
    try:
        while data := await reader.read(65536):
            again = random.random() < net.loss
            due = max(due, now() + net.takes() + (RESEND + 2 * net.delay if again else 0))
            line.put_nowait((due, now(), data))
        line.put_nowait(None)
        await sending
    except ConnectionError:
        sending.cancel()
        writer.close()


def tcp(port):
    async def came(reader, writer):
        # Knocks again once a second.
        while net.gone:
            await net.back.wait()
            await asyncio.sleep(random.uniform(0, 1))
        await asyncio.sleep(2 * net.takes())
        life = net.life
        try:
            there = await asyncio.open_connection("127.0.0.1", port)
        except ConnectionError:
            writer.close()
            return
        await asyncio.gather(pass_on(reader, there[1], life, bytes),
                             pass_on(there[0], writer, life, ours))
    return came


class Sound(asyncio.DatagramProtocol):
    """One way of the sound: `to` sends it on. In the order it was sent, however late."""

    def __init__(self, to):
        self.to, self.due = to, 0.0

    def connection_made(self, transport):
        self.transport = transport

    def datagram_received(self, data, address):
        if net.gone or random.random() < net.loss:
            return
        loop = asyncio.get_running_loop()
        self.due = max(self.due, loop.time() + net.takes())
        loop.call_at(self.due, self.to, data, address)

    def error_received(self, _):
        pass


async def udp(port, to):
    loop = asyncio.get_running_loop()
    people = {}  # by the app's address, and since which "anew"

    def from_app(data, address):
        asyncio.ensure_future(on(data, address))

    async def on(data, address):
        key = (address, net.life)
        if key not in people:
            back = lambda data, _: key[1] == net.life and front.sendto(data, address)
            people[key] = loop.create_datagram_endpoint(
                lambda: Sound(back), remote_addr=("127.0.0.1", to))
            people[key] = asyncio.ensure_future(people[key])
        (await people[key])[0].sendto(data)

    front, _ = await loop.create_datagram_endpoint(
        lambda: Sound(from_app), local_addr=("127.0.0.1", port))


async def main():
    net.back = asyncio.Event()
    following = asyncio.create_task(net.follow())
    for n in range(3):
        await asyncio.start_server(tcp(THEIRS + n), "127.0.0.1", OURS + n)
    await udp(OURS + 3, THEIRS + 3)
    print("ready", flush=True)
    await following


asyncio.run(main())
