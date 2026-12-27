"""What's on our 3D printers, how long it still takes, and who's next.

These printers are pretend ones: this program makes up what they do and keeps it in its notes.
For real ones, ask theirs in `look`, and leave out the rest of that part.
"""

import json
import os
import sys
import time
from datetime import datetime, timezone

NOTES = "notes.json"
HOUR, MINUTE = 3600, 60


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


# ---- The pretend printers ----


def thing(title, who, seconds, runs_out=None):
    """Something to print. The plastic may run out, at so many hundredths of it."""
    return {"title": title, "for": who, "seconds": seconds, "runs_out": runs_out}


# What people send once there's room in the queue, over and over.
WISHES = [
    thing("A hook for wet coats", "Sam", 55 * MINUTE),
    thing("Dragon, tail", "Robin", 3 * HOUR + 20 * MINUTE),
    thing("Stamp for the mugs", "Tove", 40 * MINUTE),
    thing("Bridge for a bass", "Kim", 2 * HOUR + 5 * MINUTE, runs_out=62),
    thing("Box for the greenhouse", "Lena", 5 * HOUR + 30 * MINUTE),
    thing("Feet for a noisy machine", "Bo", 30 * MINUTE),
]


def in_the_middle(now):
    """The printers when somebody looks for the first time."""

    def began(what, seconds_ago, state="prints"):
        return {"what": what, "from": now - seconds_ago, "state": state}

    dragon = thing("Dragon, left wing", "Robin", 4 * HOUR + 44 * MINUTE)
    foot = thing("Lamp foot", "Tove", 47 * MINUTE + 50)
    chess = thing("Chess set, white", "Kim", 6 * HOUR + 10 * MINUTE)
    pot = thing("Plant pot", "Sam", 3 * HOUR, runs_out=62)
    return {
        "printers": [
            began(dragon, 2 * HOUR + 30 * MINUTE),
            began(foot, 42 * MINUTE),
            began(chess, 7 * HOUR, "done"),
            began(pot, 2 * HOUR, "out"),
        ],
        "waiting": [
            thing("Dragon, right wing", "Robin", 4 * HOUR + 40 * MINUTE),
            thing("Spare knob for the oven", "Mira", 25 * MINUTE),
            thing("Chess set, black", "Kim", 6 * HOUR + 10 * MINUTE),
        ],
        "wishes": 0,
        "month": month(now),
        "printed": {"Robin": 14, "Tove": 9, "Kim": 7, "Lena": 4, "Sam": 2},
    }


def month(now):
    return datetime.fromtimestamp(now).strftime("%Y-%m")


def look(notes, now):
    """What the printers did since the last time."""
    if notes["month"] != month(now):
        notes["month"], notes["printed"] = month(now), {}
    for printer in notes["printers"]:
        if printer["state"] != "prints":
            continue
        what, gone = printer["what"], now - printer["from"]
        if what["runs_out"] and gone >= what["seconds"] * what["runs_out"] / 100:
            printer["state"] = "out"
        elif gone >= what["seconds"]:
            printer["state"] = "done"
            printed = notes["printed"]
            printed[what["for"]] = printed.get(what["for"], 0) + 1


def take_off(notes, printer, now):
    """The next one starts by itself, and somebody wishes for something new."""
    begins = notes["waiting"].pop(0)
    printer.update({"what": begins, "from": now, "state": "prints"})
    notes["waiting"].append(WISHES[notes["wishes"] % len(WISHES)])
    notes["wishes"] += 1
    return "Thank you! " + begins["title"] + " starts now."


def fill_up(printer, now):
    """It goes on where it stopped."""
    what = printer["what"]
    printer["from"] = now - what["seconds"] * what["runs_out"] / 100
    # A copy: the next one like it runs out again.
    printer["what"] = dict(what, runs_out=None)
    printer["state"] = "prints"
    return "Thank you! It goes on where it stopped."


# ---- The page ----


def press(notes, button, row, now):
    """Do what the button says, and answer whoever pressed it."""
    for number, printer in enumerate(notes["printers"], start=1):
        if row != "printer-" + str(number):
            continue
        if button == "off" and printer["state"] == "done":
            return take_off(notes, printer, now)
        if button == "filled" and printer["state"] == "out":
            return fill_up(printer, now)
    return "Somebody was quicker. Thanks anyway!"


def moment(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).isoformat(timespec="seconds")


def how_long(seconds):
    hours, minutes = divmod(round(seconds / MINUTE), 60)
    return (str(hours) + " h " if hours else "") + str(minutes) + " min"


def printer_row(number, printer, now):
    what, name = printer["what"], "Printer " + str(number)
    row = {
        "id": "printer-" + str(number),
        "icon": "tool",
        "title": what["title"],
        "note": name + ", for " + what["for"],
    }
    if printer["state"] == "done":
        button = {"custom_id": "off", "label": "I took it off", "style": "primary"}
        return dict(row, value="Done", tone="good", button=button)
    if printer["state"] == "out":
        note = name + " stopped at " + str(what["runs_out"]) + " %"
        button = {"custom_id": "filled", "label": "I filled it up"}
        return dict(row, note=note, value="Out of plastic", tone="warning", button=button)
    began, ends = printer["from"], printer["from"] + what["seconds"]
    # The bar moves by itself. `bar` is for a YAPP from before that.
    runs = {"from": moment(began), "until": moment(ends)}
    bar = int(100 * (now - began) / what["seconds"])
    return dict(row, runs=runs, bar=bar, tone="busy")


def page(notes, now):
    printers = enumerate(notes["printers"], start=1)
    waiting = [
        {
            "id": "waits-" + str(place),
            "lead": str(place),
            "title": what["title"],
            "note": what["for"],
            "value": how_long(what["seconds"]),
        }
        for place, what in enumerate(notes["waiting"], start=1)
    ]
    content = [
        {"type": "heading", "text": "On the printers"},
        {"type": "rows", "rows": [printer_row(n, printer, now) for n, printer in printers]},
        {"type": "heading", "text": "Waiting"},
        {"type": "rows", "rows": waiting},
    ]
    if notes["printed"]:
        who, most = max(notes["printed"].items(), key=lambda one: one[1])
        text = "Printed most this month: " + who + ", " + str(most)
        content.append({"type": "text", "text": text, "small": True})
    return content


asked = json.loads(sys.stdin.readline())
now = time.time()
notes = read_notes() or in_the_middle(now)
look(notes, now)
answer = {}
if asked["why"] == "press":
    answer["say"] = press(notes, asked["button"], asked.get("row"), now)
if not asked.get("check"):
    write_notes(notes)
answer["page"] = {"content": page(notes, now)}
print(json.dumps(answer))
