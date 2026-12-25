"""Who plays on a game server and how much memory it uses.

It asks an address that answers like this:
{"players": ["Mira", "Kofi"], "seats": 12, "memory_mb": 3600, "memory_most_mb": 4096}
"""

import json
import os
import sys
import urllib.request
from datetime import datetime, timezone

STATUS = "http://127.0.0.1:8080/status"
NOTES = "last.json"


def look():
    """How the server is now, or None if it doesn't say."""
    try:
        with urllib.request.urlopen(STATUS, timeout=10) as answer:
            found = json.load(answer)
        return {
            "players": [str(name) for name in found["players"]],
            "seats": int(found["seats"]),
            "memory": int(found["memory_mb"]),
            "memory_most": int(found["memory_most_mb"]),
            "at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        }
    except (OSError, ValueError, KeyError, TypeError) as why:
        print(f"no answer from {STATUS}: {why}", file=sys.stderr)
        return None


def last_seen():
    try:
        with open(NOTES, encoding="utf-8") as file:
            return json.load(file)
    except FileNotFoundError:
        return None


def remember(found):
    with open(NOTES + ".new", "w", encoding="utf-8") as file:
        json.dump(found, file)
    os.replace(NOTES + ".new", NOTES)


def state_row(found, now):
    row = {"id": "state", "icon": "computer", "title": "The server"}
    if now:
        return {**row, "value": "Up", "tone": "good"}
    # It may be down, or only out of reach. So this says what's known, and since when.
    row.update(value="No answer", tone="unsure")
    if found is None:
        return {**row, "note": "It hasn't answered yet."}
    return {**row, "note": "What's below is from the last answer.", "at": found["at"]}


def memory_row(found):
    used = round(100 * found["memory"] / max(found["memory_most"], 1))
    return {
        "id": "memory",
        "icon": "tool",
        "title": "Memory",
        "value": f"{found['memory'] / 1024:.1f} GB",
        "value_note": f"of {found['memory_most'] / 1024:.1f}",
        "bar": max(0, min(used, 100)),
        "tone": "warning" if used >= 90 else "good",
    }


def page(found, now):
    """What's known: `found` is how it is `now`, or how it was at the last answer."""
    if found is None:
        return [{"type": "rows", "rows": [state_row(None, False)]}]
    players = found["players"]
    names = [
        {"id": f"player-{at}", "icon": "person", "title": name}
        for at, name in enumerate(players[:50])  # a rows block has room for 50
    ]
    nobody = {"type": "text", "text": "Nobody."}
    return [
        {"type": "rows", "rows": [state_row(found, now), memory_row(found)]},
        {"type": "heading", "text": f"Playing: {len(players)} of {found['seats']}"},
        {"type": "rows", "rows": names} if names else nobody,
    ]


sys.stdin.readline()  # every run is the same here: there are no buttons
now = look()
if now:
    remember(now)
print(json.dumps({"page": {"content": page(now or last_seen(), bool(now))}}))
