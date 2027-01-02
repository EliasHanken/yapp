"""What the factory keeps, for both programs: one file, in this folder."""

import json
import os
import time

FILE = "factory.json"
# What it has for each, all of them whole numbers.
HAS = {"lit", "lamps", "hands", "machines"}


def read():
    """Everybody the game knows, by their number: how many lamps they lit, and what they have.
    `ValueError` when the file isn't one of ours, such as after somebody changed it by hand."""
    try:
        with open(FILE, encoding="utf-8") as file:
            kept = json.load(file)
    except FileNotFoundError:
        return {}
    players = kept.get("players") if isinstance(kept, dict) else None
    if not isinstance(players, dict) or not all(map(is_player, players.values())):
        raise ValueError(f"{FILE} doesn't have the shape it should")
    return players


def is_player(of):
    return isinstance(of, dict) and HAS <= of.keys() and all(type(of[what]) is int for what in HAS)


def write(players):
    # Beside it first, so a computer that stops halfway doesn't lose the old one.
    with open(FILE + ".new", "w", encoding="utf-8") as file:
        json.dump({"players": players}, file)
        file.flush()
        os.fsync(file.fileno())
    for _ in range(50):
        try:
            return os.replace(FILE + ".new", FILE)
        except PermissionError:
            # On Windows it can't be replaced in the moment the other program reads it.
            time.sleep(0.02)
    os.replace(FILE + ".new", FILE)
