"""Lamp Factory's own program. It counts, so that a page can't: a page says "pressed three
times", and never "I have a million".

It runs for as long as the helper does. What happens at its tables comes as lines of JSON on its
input, and what it says goes out the same way. It knows people by a number, and never by name."""

import json
import os
import queue
import sys
import threading
import time

import factory

# How often it counts, saves and answers, in seconds.
EVERY = 0.5
# Nobody presses faster than this for long, in presses a second, and at once.
QUICKEST, AT_ONCE = 15, 30


def costs(player):
    """What the next of each is, in lamps."""
    return {
        "hands": 25 * 2 ** (player["hands"] - 1),
        "machines": round(50 * 1.5 ** player["machines"]),
    }


class Seat:
    """Somebody at a table. A guest's lamps are only here, so they go as the guest does."""

    def __init__(self, number, player):
        self.number = number
        self.player = player
        self.may_press = AT_ONCE
        self.heard = 0
        self.news = True


class Game:
    def __init__(self):
        try:
            self.players = factory.read()
        except (ValueError, KeyError, TypeError):
            # Not one this program can read. It's kept, and a new one begins.
            os.replace(factory.FILE, factory.FILE + ".broken")
            print(f"{factory.FILE} can't be read: it's in {factory.FILE}.broken", file=sys.stderr)
            self.players = {}
        self.tables = {}
        self.forgot = []
        self.changed = False

    def hears(self, word):
        if "here" in word:
            self.here(word["here"]["table"], word["here"]["people"])
        elif "tables" in word:
            # These are all there are. What was at another is over.
            self.tables = {t: s for t, s in self.tables.items() if t in word["tables"]}
        elif "gone" in word:
            self.tables.pop(word["gone"]["table"], None)
        elif "say" in word:
            seat = self.tables.get(word["say"]["table"], {}).get(word["say"]["from"])
            if seat and isinstance(word["say"]["m"], dict):
                self.does(seat, word["say"]["m"])
        elif "forget" in word:
            number = word["forget"]["player"]
            self.players.pop(number, None)
            self.forgot.append(number)
            self.changed = True
        elif "away" in word:
            # Nobody hears us. Each table comes again once the line is back.
            self.tables = {}

    def here(self, table, people):
        before = self.tables.get(table, {})
        now = {}
        for one in people:
            number, seat = one["player"], before.get(one["seat"])
            if seat is None or seat.number != number:
                new = {"lit": 0, "lamps": 0, "hands": 1, "machines": 0}
                seat = Seat(number, self.players.get(number, new))
            # Told again each time: their page may be a new one.
            seat.news = True
            now[one["seat"]] = seat
        self.tables[table] = now

    def does(self, seat, said):
        player = seat.player
        times, buys = said.get("press"), said.get("buy")
        if type(times) is int and 0 < times <= 100:
            seat.heard += times
            times = min(times, int(seat.may_press))
            seat.may_press -= times
            self.lights(seat, times * player["hands"])
        elif buys in ("hands", "machines"):
            cost = costs(player)[buys]
            if player["lamps"] >= cost:
                player["lamps"] -= cost
                player[buys] += 1
                self.keep(seat)
        seat.news = True

    def lights(self, seat, lamps):
        if lamps:
            seat.player["lit"] += lamps
            seat.player["lamps"] += lamps
            self.keep(seat)
            seat.news = True

    def keep(self, seat):
        if seat.number:
            self.players[seat.number] = seat.player
            self.changed = True

    def works(self, second):
        """The machines of everybody who's here. `second`: a whole one has gone by."""
        for seat in self.seats():
            seat.may_press = min(AT_ONCE, seat.may_press + QUICKEST * EVERY)
            if second:
                self.lights(seat, seat.player["machines"])

    def seats(self):
        return [seat for seats in self.tables.values() for seat in seats.values()]

    def save(self):
        if self.changed:
            factory.write(self.players)
            self.changed = False

    def says(self):
        """What to tell, once it's saved: nobody hears of a lamp that could still be lost."""
        for number in self.forgot:
            yield {"forgot": {"player": number}}
        self.forgot = []
        for table, seats in self.tables.items():
            for number, seat in seats.items():
                if seat.news:
                    cost = costs(seat.player)
                    m = dict(seat.player, heard=seat.heard, guest=seat.number is None)
                    m.update(hands_cost=cost["hands"], machine_costs=cost["machines"])
                    yield {"say": {"table": table, "to": {"seat": number}, "m": m}}
                    seat.news, seat.heard = False, 0


def main():
    words = queue.Queue()

    def listen():
        for line in sys.stdin:
            words.put(json.loads(line))
        words.put(None)

    # Beside the counting, so that it's always listened to.
    threading.Thread(target=listen, daemon=True).start()
    game, counts = Game(), 0
    until = time.monotonic() + EVERY
    while True:
        left = until - time.monotonic()
        if left <= 0:
            counts += 1
            until = time.monotonic() + EVERY
            game.works(second=counts % 2 == 0)
            game.save()
            for says in game.says():
                print(json.dumps(says), flush=True)
            continue
        try:
            word = words.get(timeout=left)
        except queue.Empty:
            continue
        if word is None:
            # All is to stop.
            return game.save()
        game.hears(word)


main()
