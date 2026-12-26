"""A box on the roof: when the space station flies over, the wind, and what the radio hears.

This roof is a pretend one: this program makes up the wind, the passes and the radio from the
time alone, so it needs no notes for them. For a real one, ask the station in `wind` and
`heard`, and take the passes from where you look them up.
"""

import json
import math
import os
import sys
import time
from datetime import datetime, timezone

NOTES = "notes.json"
HOUR, MINUTE = 3600, 60
# The chart: half a day, with a number every six minutes.
EVERY = 6 * MINUTE
NUMBERS = 120
# The flag comes down when it blows harder than this, in metres a second.
FLAG = 12
# The radio writes a line every ten seconds, and the page shows the newest.
HEARS = 10
LINES = 6
PRETEND = "A pretend roof: this program makes up the wind, the passes and the radio."


def read_notes():
    try:
        with open(NOTES, encoding="utf-8") as file:
            return json.load(file)
    except (FileNotFoundError, ValueError):
        # None yet, or not ones this program can read: begin anew.
        return {}


def write_notes(notes):
    # Beside it first, so a computer that stops halfway doesn't lose the old notes.
    with open(NOTES + ".new", "w", encoding="utf-8") as file:
        json.dump(notes, file)
    os.replace(NOTES + ".new", NOTES)


# ---- The pretend roof ----

# The station is round the world in about this long. Here it's over the roof each time.
ROUND = 92 * MINUTE


def wind(when):
    """Metres a second: slow weather, with gusts on it. The same for a moment, whenever asked."""
    slow = 2.6 * math.sin(when / 9100) + 1.4 * math.sin(when / 2300 + 1)
    gusts = 0.9 * math.sin(when / 410 + 2) + 0.5 * math.sin(when / 97)
    return round(max(0.0, 7.6 + slow + gusts), 1)


def passes(now):
    """When it last flew over, and when it does next."""
    last = int(now) // ROUND * ROUND
    return last, last + ROUND


def clock(seconds):
    # This computer's own, as a radio beside it would write it.
    return datetime.fromtimestamp(seconds).strftime("%H:%M:%S")


def heard(now):
    """The radio's newest lines, the oldest first."""
    newest = int(now) // HEARS
    lines = []
    for slot in range(newest - LINES + 1, newest + 1):
        when = slot * HEARS
        if slot % LINES == 2:
            # A weather balloon on its way down: the one line to look at.
            up = 30000 - (slot % 1800) * 15
            words = " heard, " + format(up, ",") + " m up, falling"
            text = [[clock(when), "soft"], " ", ["balloon R21", "purple"], words]
            lines.append({"text": text, "mark": "here"})
            continue
        blows = format(wind(when), ".1f").rjust(4)
        side = ("NW", "NNW", "NW", "WNW")[slot % 4].ljust(3)
        warm = format(4.0 + (slot % 3) / 10, ".1f")
        between = " m/s " + side + " 1003 hPa "
        text = [[clock(when), "soft"], " wind ", [blows, "strong"], between, [warm + " °C", "teal"]]
        lines.append({"text": text})
    return lines


# ---- The page ----


def press(room, button, by, now):
    """Do what the button says, and answer whoever pressed it."""
    if button != "saw":
        return "That button is from an older page. Look again."
    last, _ = passes(now)
    if room.get("pass") != last:
        # A new pass: nobody saw this one yet.
        room["pass"], room["saw"] = last, []
    # Each for themselves: a second press takes it back.
    if by["id"] in room["saw"]:
        room["saw"].remove(by["id"])
        return "Not seen after all. Clouds, probably."
    room["saw"].append(by["id"])
    return "You saw it! It was 400 kilometres up."


def moment(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).isoformat(timespec="seconds")


def chart(now):
    # On whole steps, so that the numbers of a minute ago stay where they were.
    last = int(now) // EVERY * EVERY
    began = last - (NUMBERS - 1) * EVERY
    blew = [wind(began + step * EVERY) for step in range(NUMBERS)]
    return {
        "type": "chart",
        "label": "Wind on the roof, metres a second",
        "low": 0,
        "high": 15,
        "from": moment(began),
        "every_seconds": EVERY,
        "series": [{"name": "Wind", "values": blew}],
        "limit": {"at": FLAG, "label": "We take the flag down at " + str(FLAG)},
    }


def flag_row(now):
    row = {"id": "flag", "icon": "place", "title": "The flag"}
    if wind(now) > FLAG:
        return dict(row, value="Down", note="It blows too hard for it", tone="warning")
    return dict(row, value="Up", tone="good")


def page(room, now):
    last, coming = passes(now)
    saw = room["saw"] if room.get("pass") == last else []
    seen = "Nobody saw it" if not saw else str(len(saw)) + " saw it"
    rows = [
        {
            "id": "station",
            "icon": "star",
            "title": "The space station flies over",
            "note": "Look south-west. It's the bright one that doesn't blink",
            "tone": "busy",
            # The time left counts down by itself.
            "runs": {"from": moment(last), "until": moment(coming)},
        },
        {
            "id": "last",
            "icon": "clock",
            "title": "It last flew over",
            "at": moment(last),
            "value": seen,
        },
        {
            "id": "rain",
            "icon": "home",
            "title": "Rain",
            "value": "None before midnight",
            "tone": "good",
        },
        flag_row(now),
    ]
    radio = {"id": "radio", "title": "What the station hears", "lines": heard(now)}
    return [
        {"type": "rows", "rows": rows},
        chart(now),
        {"type": "lines", "sheets": [radio]},
        # Right after the lines, a small text is at the foot of their box.
        {"type": "text", "text": "The newest lines, once a minute.", "small": True},
        {"type": "button", "custom_id": "saw", "label": "I saw it!", "style": "primary"},
        {"type": "text", "text": PRETEND, "small": True},
    ]


asked = json.loads(sys.stdin.readline())
now = time.time()
notes = read_notes()
room = notes.get(asked["channel"]) or {"pass": None, "saw": []}
answer = {}
if asked["why"] == "press":
    answer["say"] = press(room, asked["button"], asked["by"], now)
    if not asked.get("check"):
        notes[asked["channel"]] = room
        write_notes(notes)
answer["page"] = {"content": page(room, now)}
print(json.dumps(answer))
