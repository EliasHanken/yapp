"""Who comes to Saturday's match, who drives, and who has the shirts."""

import json
import os
import sys
from datetime import date, datetime, timedelta

TEAM = 11
# Who we play, one Saturday after another, and whose field it is on.
MATCHES = [
    ("Eastfield", "their field"),
    ("Mill Lane", "our field"),
    ("the Harbour Boys", "their field"),
    ("Old Quarry", "our field"),
]
# Where a car leaves from, and when. Each has room for so many beside whoever drives.
CARS = {"station": "from the station, 12:15", "school": "from the school, 12:20"}
SEATS = 3
# What somebody has to do, and its picture.
JOBS = {"shirts": ("Wash the shirts", "tool"), "oranges": ("Bring oranges", "star")}
# Who washed the shirts before this panel was there, and how often in a row.
WASHED = {"name": "Bo", "times": 2}
TIMES = {2: "second time in a row", 3: "third time in a row", 4: "fourth time in a row"}
NOTES = "notes.json"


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


def next_match():
    """The day of the next one, on this computer's clock. A match is over at four."""
    now = datetime.now()
    day = now.date() + timedelta(days=(5 - now.weekday()) % 7)
    if day == now.date() and now.hour >= 16:
        day += timedelta(days=7)
    return day


def washers(week):
    """Who had the shirts last, and how often in a row, this week's included."""
    washed, job = week["washed"], week["jobs"].get("shirts")
    if not job:
        return washed
    same = job["name"] == washed["name"]
    return {"name": job["name"], "times": washed["times"] + 1 if same else 1}


def this_week(notes, channel, day):
    """What this channel knows about the match on `day`. Each week starts empty."""
    week = notes.get(channel)
    if week and week["day"] == day.isoformat():
        return week
    return {
        "day": day.isoformat(),
        "first": week["first"] if week else day.isoformat(),
        "washed": washers(week) if week else WASHED,
        "coming": [],
        "cars": {},
        "jobs": {},
    }


def leave_the_cars(week, who):
    for car in week["cars"].values():
        if car["driver"] == who:
            # Nobody stays sitting in a car that isn't going.
            car["driver"] = None
            car["seats"] = []
        if who in car["seats"]:
            car["seats"].remove(who)


def comes(week, who):
    if who not in week["coming"]:
        week["coming"].append(who)


def press(week, button, row, by):
    """Do what the button says, and answer whoever pressed it."""
    who = by["id"]
    if button == "coming":
        comes(week, who)
        return "See you on Saturday!"
    if button == "not":
        leave_the_cars(week, who)
        if who in week["coming"]:
            week["coming"].remove(who)
        theirs = [name for name, job in week["jobs"].items() if job["id"] == who]
        for name in theirs:
            del week["jobs"][name]
        return "A pity. See you another time."
    if button == "will" and row in JOBS:
        job = week["jobs"].setdefault(row, {"id": who, "name": by["name"]})
        return "Thank you!" if job["id"] == who else "Somebody was quicker. Thanks anyway!"
    if button in ("drive", "seat") and row in CARS:
        car = week["cars"].get(row, {"driver": None, "seats": []})
        if button == "drive":
            if car["driver"] not in (None, who):
                return "Somebody was quicker. Take a seat with them?"
            leave_the_cars(week, who)
            car["driver"] = who
            said = "Thank you for driving!"
        elif who in car["seats"]:
            car["seats"].remove(who)
            said = "Your seat is free again. You're still coming."
        elif car["driver"] == who:
            return "That's your own car."
        elif len(car["seats"]) >= SEATS:
            return "Sorry, that car is full."
        else:
            leave_the_cars(week, who)
            car["seats"].append(who)
            said = "You have a seat, " + CARS[row] + "."
        week["cars"][row] = car
        comes(week, who)
        return said
    return "That button is from an older page. Look again."


def car_row(name, car):
    if not car or not car["driver"]:
        return {
            "id": name,
            "icon": "car",
            "title": "A car",
            "note": CARS[name],
            "value": "Nobody yet",
            "tone": "unsure",
            "button": {"custom_id": "drive", "label": "I'll drive"},
        }
    row = {"id": name, "person": car["driver"], "note": CARS[name]}
    free = SEATS - len(car["seats"])
    if free == 0:
        return dict(row, value="Full", tone="off")
    seats = "1 seat free" if free == 1 else str(free) + " seats free"
    # The people in `on` see the button pressed in.
    seat = {"custom_id": "seat", "label": "Take a seat", "style": "primary", "on": car["seats"]}
    return dict(row, value=seats, tone="good", button=seat)


def job_row(name, week):
    title, icon = JOBS[name]
    job = week["jobs"].get(name)
    row = {"id": name, "icon": icon, "title": title}
    if not job:
        will = {"custom_id": "will", "label": "I will"}
        return dict(row, value="Nobody yet", tone="unsure", button=will)
    row["value"] = job["name"]
    times = washers(week)["times"]
    if name == "shirts" and times > 1:
        row["note"] = TIMES.get(times, "again, and again")
    return row


def page(week, day):
    weeks = (day - date.fromisoformat(week["first"])).days // 7
    against, field = MATCHES[weeks % len(MATCHES)]
    coming = week["coming"]
    content = [
        {"type": "heading", "text": "Saturday, against " + against},
        {"type": "text", "text": "Kick-off at 14:00, " + field + ". Meet at 12:45."},
        {"type": "heading", "text": "Coming, " + str(len(coming)) + " of " + str(TEAM)},
    ]
    if coming:  # a people block needs somebody in it
        content.append({"type": "people", "ids": coming})
    return content + [
        {"type": "heading", "text": "Who drives"},
        {"type": "rows", "rows": [car_row(name, week["cars"].get(name)) for name in CARS]},
        {"type": "heading", "text": "Somebody has to"},
        {"type": "rows", "rows": [job_row(name, week) for name in JOBS]},
        {"type": "button", "custom_id": "coming", "label": "I'm coming", "style": "primary"},
        {"type": "button", "custom_id": "not", "label": "Can't this time"},
    ]


asked = json.loads(sys.stdin.readline())
day = next_match()
notes = read_notes()
week = this_week(notes, asked["channel"], day)
answer = {}
if asked["why"] == "press":
    answer["say"] = press(week, asked["button"], asked.get("row"), asked["by"])
    notes[asked["channel"]] = week
    write_notes(notes)
answer["page"] = {"content": page(week, day)}
print(json.dumps(answer))
