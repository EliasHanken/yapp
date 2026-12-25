"""Who's coming on Thursday, and how many places are taken."""

import json
import os
import sys
from datetime import datetime, timedelta

SEATS = 10
NOTES = "notes.json"


def read_notes():
    try:
        with open(NOTES, encoding="utf-8") as file:
            return json.load(file)
    except FileNotFoundError:
        return {}


def write_notes(notes):
    # Beside it first, so a computer that stops halfway doesn't lose the old notes.
    with open(NOTES + ".new", "w", encoding="utf-8") as file:
        json.dump(notes, file)
    os.replace(NOTES + ".new", NOTES)


def next_thursday():
    """The next Thursday at 19:00 on this computer's clock. A game lasts two hours."""
    now = datetime.now()
    start = now.replace(hour=19, minute=0, second=0, microsecond=0)
    start += timedelta(days=(3 - now.weekday()) % 7)
    if now > start + timedelta(hours=2):
        start += timedelta(days=7)
    return start.astimezone()


asked = json.loads(sys.stdin.readline())
start = next_thursday()
answer = {}

# One list for each channel and each Thursday, so next week starts empty.
notes = read_notes()
channel = asked["channel"]
day = start.date().isoformat()
if notes.get(channel, {}).get("day") != day:
    notes[channel] = {"day": day, "coming": []}
coming = notes[channel]["coming"]

if asked["why"] == "press" and asked["button"] == "in":
    who = asked["by"]["id"]
    if who in coming:
        coming.remove(who)
        answer["say"] = "You're out. See you another time."
    elif len(coming) < SEATS:
        coming.append(who)
        answer["say"] = "You're in. See you on Thursday!"
    else:
        answer["say"] = "Sorry, it's full."
    write_notes(notes)

content = [
    {"type": "time", "label": "We start", "at": start.isoformat()},
    {"type": "progress", "label": "Coming", "value": len(coming), "max": SEATS},
    {
        "type": "rows",
        "rows": [
            {
                "id": "me",
                "icon": "calendar",
                "title": "Are you coming?",
                # The people in `on` see the button pressed in.
                "button": {"custom_id": "in", "label": "I'm in", "on": coming},
            }
        ],
    },
]
if coming:  # a people block needs somebody in it
    content.append({"type": "people", "label": "Who's in", "ids": coming})

answer["page"] = {"content": content}
print(json.dumps(answer))
