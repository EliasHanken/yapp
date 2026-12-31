"""Which plants need water, and who watered them last.

Try it in this folder, without YAPP:  yapp-panel check --say "who needs water?"
"""

import json
import os
import re
import sys
from datetime import datetime, timedelta

NOTES = "notes.json"
HELP = (
    "Write one of these after my name:\n"
    "- who needs water?\n"
    "- watered basil\n"
    "- add basil every 3 days"
)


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


def who_needs_water(plants, now):
    dry = []
    for name, plant in plants.items():
        due = datetime.fromisoformat(plant["watered"]) + timedelta(days=plant["days"])
        if due <= now:
            dry.append(name)
    if not plants:
        return "I don't know any plants yet. Write: add basil every 3 days"
    if not dry:
        return "Nobody is thirsty today."
    return "These need water: " + ", ".join(sorted(dry)) + "."


def answer_to(text, who, plants, now):
    """The answer, and whether the notes changed. What people wrote is only looked at and
    remembered: it's never run, and never the name of a file."""
    words = " ".join(text.split())
    small = words.lower()
    if "water?" in small or small in ("who needs water", "water"):
        return {"say": who_needs_water(plants, now)}, False

    watered = re.fullmatch(r"watered (?:the )?(.+)", small)
    if watered:
        name = watered.group(1).rstrip(".!")
        if name not in plants:
            return {"say": "I don't know that plant. Write: add basil every 3 days"}, False
        plants[name]["watered"] = now.isoformat()
        return {"post": f"{who} watered the {name}. Thank you!"}, True

    add = re.fullmatch(r"add (?:the )?(.{1,40}?) every ([0-9]{1,2}) days?", small)
    if add and int(add.group(2)) > 0:
        name, days = add.group(1), int(add.group(2))
        if name not in plants and len(plants) >= 50:
            return {"say": "I can remember 50 plants, and that's how many I have."}, False
        plants[name] = {"days": days, "watered": now.isoformat()}
        often = "every day" if days == 1 else f"every {days} days"
        return {"say": f"I'll remember the {name}: water {often}."}, True

    return {"say": HELP}, False


asked = json.loads(sys.stdin.readline())
notes = read_notes()
# The plants of each channel are its own.
plants = notes.setdefault(asked["channel"], {})
answer, changed = answer_to(asked["text"], asked["by"]["name"], plants, datetime.now())
if changed and not asked.get("check"):
    write_notes(notes)
print(json.dumps(answer))
