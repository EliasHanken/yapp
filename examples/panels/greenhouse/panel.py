"""A greenhouse: how wet the soil was over the last day, and a button that waters it.

This greenhouse is a pretend one: this program makes up how the soil dries and keeps who
watered in its notes. For a real one, ask its box in `soil` and `water`, and leave out the rest
of that part.
"""

import json
import os
import sys
import time
from datetime import datetime, timezone

NOTES = "notes.json"
HOUR, MINUTE = 3600, 60
# The chart: a day, with a number every twelve minutes.
EVERY = 12 * MINUTE
NUMBERS = 120
# Below this the tomatoes hang their heads.
TOO_DRY = 30
# How often somebody may water in a day. The box in the greenhouse has the same limit.
A_DAY = 2
WATERS = 5 * MINUTE
PRETEND = "A pretend greenhouse: this program makes up the soil and the window."


def read_notes():
    try:
        with open(NOTES, encoding="utf-8") as file:
            return json.load(file)
    except (FileNotFoundError, ValueError):
        # None yet, or not ones this program can read: begin anew.
        return None


def write_notes(notes):
    # Beside it first, so a computer that stops halfway doesn't lose the old notes.
    with open(NOTES + ".new", "w", encoding="utf-8") as file:
        json.dump(notes, file)
    os.replace(NOTES + ".new", NOTES)


# ---- The pretend greenhouse ----

# A minute of water makes the soil this much wetter, and an hour of sun this much drier.
A_MINUTE_ADDS = 3.25
AN_HOUR_TAKES = 1.13
WETTEST, DRIEST = 80, 5


def first(now):
    """As if Tove watered for eight minutes, nearly a day ago, and nobody since."""
    began = now - 23 * HOUR
    return {
        # How wet it was at a moment before every watering in `watered`.
        "soil": {"at": began, "wet": 36},
        "watered": [{"at": began, "seconds": 8 * MINUTE, "by": "Tove"}],
        "window": False,
    }


def soil(room, when):
    """How wet the soil was at `when`, in hundredths of all it can hold."""
    at, wet = room["soil"]["at"], room["soil"]["wet"]

    def dries(until):
        return max(DRIEST, wet - AN_HOUR_TAKES * max(0, until - at) / HOUR)

    for water in room["watered"]:
        if when <= water["at"]:
            break
        wet, at = dries(water["at"]), water["at"]
        ends = min(when, at + water["seconds"])
        wet, at = min(WETTEST, wet + A_MINUTE_ADDS * (ends - at) / MINUTE), ends
    return dries(when)


def forget(room, now):
    """Keep the chart's day and a little more: what's older is one number."""
    keep = now - NUMBERS * EVERY - HOUR
    # But for the last time, which the page tells however long ago it was.
    old = [water for water in room["watered"][:-1] if water["at"] + water["seconds"] < keep]
    if old:
        # As the last of them ended, which is before the next one began.
        ended = old[-1]["at"] + old[-1]["seconds"]
        room["soil"] = {"at": ended, "wet": soil(room, ended)}
        room["watered"] = room["watered"][len(old) :]


# ---- The page ----


def today(room, now):
    return [water for water in room["watered"] if water["at"] > now - 24 * HOUR]


def press(room, button, by, now):
    """Do what the button says, and answer whoever pressed it."""
    if button == "water":
        last = room["watered"][-1] if room["watered"] else None
        if last and now < last["at"] + last["seconds"]:
            return "It's being watered right now."
        if len(today(room, now)) >= A_DAY:
            return "That's twice in a day already. More would drown them."
        room["watered"].append({"at": now, "seconds": WATERS, "by": by["name"]})
        return "Watering for five minutes. The tomatoes thank you."
    if button == "window":
        room["window"] = not room["window"]
        return "The window is open." if room["window"] else "The window is closed."
    return "That button is from an older page. Look again."


def moment(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).isoformat(timespec="seconds")


def chart(room, now):
    # On whole steps, so that the numbers of a minute ago stay where they were.
    last = int(now) // EVERY * EVERY
    began = last - (NUMBERS - 1) * EVERY
    wet = [round(soil(room, began + step * EVERY)) for step in range(NUMBERS)]
    return {
        "type": "chart",
        "label": "How wet the soil is",
        "unit": "%",
        "low": 0,
        "high": 80,
        "from": moment(began),
        "every_seconds": EVERY,
        "series": [{"name": "Soil", "values": wet}],
        "limit": {"at": TOO_DRY, "label": "Too dry below " + str(TOO_DRY) + " %"},
    }


def watered_row(room, now):
    row = {"id": "watered", "icon": "clock", "title": "Last watered"}
    if not room["watered"]:
        return dict(row, value="Not in the last day", tone="unsure")
    last = room["watered"][-1]
    ends = last["at"] + last["seconds"]
    minutes = str(last["seconds"] // MINUTE) + " minutes, by " + last["by"]
    if now < ends:
        # The bar moves by itself until the water stops.
        runs = {"from": moment(last["at"]), "until": moment(ends)}
        return dict(row, title="Watering", note="for " + minutes, tone="busy", runs=runs)
    return dict(row, note="for " + minutes, at=moment(last["at"]))


def page(room, now):
    open_ = room["window"]
    rows = [
        # A real box would measure it. Here an open window lets three degrees out.
        {
            "id": "warmth",
            "icon": "home",
            "title": "Warmth",
            "value": "18 °C" if open_ else "21 °C",
            "tone": "good",
        },
        {
            "id": "window",
            "icon": "home",
            "title": "Window",
            "value": "Open" if open_ else "Closed",
            "tone": "busy" if open_ else "off",
        },
        watered_row(room, now),
    ]
    left = A_DAY - len(today(room, now))
    often = "Twice a day at most. The box in the greenhouse has the same limit."
    if left <= 0:
        often = "Watered twice in a day: that's all for now. " + often
    return [
        chart(room, now),
        {"type": "rows", "rows": rows},
        {
            "type": "button",
            "custom_id": "water",
            "label": "Water for 5 minutes",
            "style": "primary",
        },
        {
            "type": "button",
            "custom_id": "window",
            "label": "Close the window" if open_ else "Open the window",
        },
        {"type": "text", "text": often, "small": True},
        {"type": "text", "text": PRETEND, "small": True},
    ]


asked = json.loads(sys.stdin.readline())
now = time.time()
notes = read_notes() or {}
room = notes.get(asked["channel"]) or first(now)
forget(room, now)
answer = {}
if asked["why"] == "press":
    answer["say"] = press(room, asked["button"], asked["by"], now)
if not asked.get("check"):
    notes[asked["channel"]] = room
    write_notes(notes)
answer["page"] = {"content": page(room, now)}
print(json.dumps(answer))
