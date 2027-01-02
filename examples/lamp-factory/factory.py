"""What the factory keeps, for both programs: one file, in this folder."""

import json
import os
import time

FILE = "factory.json"


def read():
    """Everybody the game knows, by their number: how many lamps they lit, and what they have."""
    try:
        with open(FILE, encoding="utf-8") as file:
            return json.load(file)["players"]
    except FileNotFoundError:
        return {}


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
