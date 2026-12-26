"""A band's songs: which mix waits for whose ears, the chords, and the plan for Friday.

The songs are part of this program. Change them here, or read them from files beside it.
"""

import json
import os
import sys

# How many play in the band.
BAND = 4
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


# ---- The songs ----


def part(name):
    return {"text": [[name, "soft"]]}


def chords(written):
    return {"text": [[written, "purple"]]}


# Letters of one width keep each chord over its word, so the spaces count.
NIGHT_BUS = [
    part("Verse 1"),
    chords("Am                F"),
    "Last bus out, and the rain comes down",
    chords("C               G"),
    "Same four faces from the edge of town",
    "",
    part("Chorus, everyone"),
    chords("F          G          Am"),
    # Where the band is today: people land on the line that says `here`.
    {"text": "Night bus, night bus, take it slow", "mark": "here"},
    chords("F        G           C"),
    "One more song before we go",
]

HARBOUR_LIGHTS = [
    part("Verse 1"),
    chords("Dm              Bb"),
    "Harbour lights, they never sleep",
    chords("F              C"),
    "They count the boats, they guard the deep",
]


def at(time, what, who="", mark=None):
    one = {"text": [[time, "soft"], "  " + what.ljust(22), [who, "soft"]]}
    if mark:
        one["mark"] = mark
    return one


FRIDAY = [
    at("18:00", "Load the van", "Sam, Kim"),
    at("19:30", "Sound check", "everyone"),
    at("20:15", "Soup"),
    at("21:00", "We play", mark="here"),
    at("22:10", "Load the van again", "Sam, sorry"),
]

SHEETS = [
    {"id": "night-bus", "title": "Night Bus", "lines": NIGHT_BUS},
    {"id": "harbour-lights", "title": "Harbour Lights", "lines": HARBOUR_LIGHTS},
    {"id": "friday", "title": "Friday's plan", "lines": FRIDAY},
]

# ---- The page ----


def press(heard, button, by):
    """Do what the button says, and answer whoever pressed it."""
    if button != "heard":
        return "That button is from an older page. Look again."
    # Each for themselves: a second press takes it back.
    if by["id"] in heard:
        heard.remove(by["id"])
        return "Not heard after all. It waits for your ears."
    heard.append(by["id"])
    return "Thank you! Tell Kim what you think."


def mix_row(heard):
    row = {
        "id": "night-bus-4",
        "icon": "music",
        "title": "Night Bus, mix 4",
        "note": "Kim: “more bass, less me”",
    }
    # The people in `on` see the button pressed in.
    button = {"custom_id": "heard", "label": "I heard it", "style": "primary", "on": heard}
    if len(heard) >= BAND:
        return dict(row, value="Everyone heard it", tone="good", button=button)
    waits = str(len(heard)) + " of " + str(BAND) + " heard it"
    return dict(row, value=waits, tone="unsure", button=button)


def page(heard):
    songs = [
        mix_row(heard),
        {
            "id": "harbour-lights-2",
            "icon": "music",
            "title": "Harbour Lights, mix 2",
            "note": "Kim has it tonight",
            "value": "Being mixed",
            "tone": "busy",
        },
        {
            "id": "paper-boats",
            "icon": "music",
            "title": "Paper Boats",
            "note": "Everyone said yes on Sunday",
            "value": "Finished",
            "tone": "good",
        },
    ]
    return [
        {"type": "heading", "text": "Waiting for your ears"},
        {"type": "rows", "rows": songs},
        {"type": "lines", "sheets": SHEETS},
        # Right after the lines, a small text is at the foot of their box.
        {"type": "text", "text": "Letters of one width keep each chord over its word.", "small": True},
    ]


asked = json.loads(sys.stdin.readline())
notes = read_notes()
heard = notes.get(asked["channel"], [])
answer = {}
if asked["why"] == "press":
    answer["say"] = press(heard, asked["button"], asked["by"])
    if not asked.get("check"):
        notes[asked["channel"]] = heard
        write_notes(notes)
answer["page"] = {"content": page(heard)}
print(json.dumps(answer))
