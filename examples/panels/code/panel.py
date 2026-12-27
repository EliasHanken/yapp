"""A change to look at: what it does to the code, whether its tests pass, and who looks at it.

The change and its tests are pretend ones, and part of this program. For real ones, read the
change from where your code lives and run your own tests, in place of that part.
"""

import json
import os
import sys
import time
from datetime import datetime, timezone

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


# ---- The pretend change ----

# How long its tests take, in seconds.
TESTS = 41


def line(number, *words, mark=None):
    """A line of a file: its number, its words, and what matters about it."""
    one = {"n": number, "text": list(words)}
    if mark:
        one["mark"] = mark
    return one


def ink(colour):
    return lambda words: [words, colour]


# The colours are this program's choice: YAPP knows no language.
word, name, kind, said, pale, value = map(ink, ["purple", "blue", "teal", "green", "soft", "yellow"])
stop = ["    ", word("pub fn"), " ", name("stop"), "(&", word("mut"), " self)"]
clear = ["        self.players.", name("clear"), "();"]

SERVER = {
    "id": "server",
    "title": "server.rs",
    "lines": [
        line(38, word("impl"), " ", kind("Server"), " {"),
        line(39, "    ", pale("/// Ends the evening for everyone.")),
        line(40, *stop, " {", mark="removed"),
        line(41, *clear, mark="removed"),
        line(40, *stop, " -> ", kind("Result"), "<()> {", mark="added"),
        line(41, "        ", pale("// Save first: a stop must never cost a roof."), mark="added"),
        line(42, "        self.world.", name("save"), "()?;", mark="added"),
        line(43, *clear, mark="added"),
        line(44, "        self.", name("note"), "(", said('"Stopping the server"'), ");"),
        line(45, "        ", kind("Ok"), "(())", mark="added"),
        line(46, "    }"),
        line(47, "}"),
    ],
}

COMPOSE = {
    "id": "compose",
    "title": "compose.yml",
    "lines": [
        line(1, name("services"), ":"),
        line(2, "  ", name("minecraft"), ":"),
        line(3, "    ", name("image"), ": ", said("minecraft:1.21")),
        # People land on the line that says `here`.
        line(4, "    ", name("memory"), ": ", value("4g"), "    ", pale("# this was too little"), mark="here"),
        line(5, "    ", name("restart"), ": ", said("unless-stopped")),
        line(6, "    ", name("ports"), ": [", value("25565"), "]"),
        line(7, "    ", name("environment"), ":"),
        line(8, "      ", name("MAX_PLAYERS"), ": ", value("8")),
        # What's secret never gets as far as the page.
        line(9, "      ", name("MAIL_PASSWORD"), ": ", pale("hidden")),
    ],
}

BEGAN = [{"text": [["$ cargo test", "strong"]]}, "   Compiling northside v0.4.0"]
ENDED = [
    "    Finished in " + str(TESTS) + " s",
    {"text": ["test saves_before_stopping ... ", said("ok")]},
    {"text": ["test counts_players ... ", said("ok")]},
    {"text": ["test a_full_disk_is_told ... ", ["FAILED", "red"]], "mark": "bad"},
    "",
    {"text": [["thread", "red"], " panicked at src/disk.rs:57"]},
    {"text": ["  left:  ", value('"Saved"')]},
    {"text": ["  right: ", value('"The disk is full"')]},
    "",
    {"text": ["41 passed, ", ["1 failed", "red"]]},
]


def running(room, now):
    """Whether its tests run at this moment."""
    return room["began"] is not None and now < room["began"] + TESTS


# ---- The page ----


def press(room, button, by, now):
    """Do what the button says, and answer whoever pressed it."""
    looks = room["looks"]
    if button == "look":
        if looks and looks["id"] != by["id"]:
            return looks["name"] + " was quicker. Two can look, of course."
        room["looks"] = {"id": by["id"], "name": by["name"]}
        return "It's yours to look at. Thank you!"
    if button == "leave":
        if looks and looks["id"] != by["id"]:
            return "Only " + looks["name"] + " can give it back."
        room["looks"] = None
        return "It waits for somebody again."
    if button == "again":
        if running(room, now):
            return "They run already."
        room["began"] = now
        return "The tests run again. That takes " + str(TESTS) + " seconds."
    return "That button is from an older page. Look again."


def moment(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).isoformat(timespec="seconds")


def change_row(room, now):
    row = {
        "id": "change",
        "icon": "code",
        "title": "Save the world before stopping",
        "note": "Change 218, by Bo. 3 files",
    }
    if running(room, now):
        # The bar moves by itself until they're through.
        ends = room["began"] + TESTS
        runs = {"from": moment(room["began"]), "until": moment(ends)}
        return dict(row, value="Its tests run", tone="busy", runs=runs)
    return dict(row, value="1 test failed", value_note="41 of 42 passed", tone="bad")


def looks_row(room):
    looks = room["looks"]
    if not looks:
        look = {"custom_id": "look", "label": "I'll look", "style": "primary"}
        row = {"id": "looks", "icon": "people", "title": "Who looks at it"}
        return dict(row, value="Nobody yet", tone="unsure", button=look)
    # With `person`, YAPP shows their picture and the name they have today.
    leave = {"custom_id": "leave", "label": "I can't after all"}
    return {"id": "looks", "person": looks["id"], "note": "looks at it", "button": leave}


def page(room, now):
    tests = running(room, now)
    broke = {"id": "broke", "title": "What broke", "lines": BEGAN + ([] if tests else ENDED)}
    colours = "Green lines are new, red lines go. The bot chose the colours."
    content = [
        {"type": "rows", "rows": [change_row(room, now), looks_row(room)]},
        {"type": "lines", "sheets": [SERVER, COMPOSE, broke]},
        # Right after the lines, a small text is at the foot of their box.
        {"type": "text", "text": colours, "small": True},
    ]
    if not tests:
        content.append({"type": "button", "custom_id": "again", "label": "Run the tests again"})
    pretend = "A pretend change. Its tests take " + str(TESTS) + " seconds, and the same one fails each time."
    return content + [{"type": "text", "text": pretend, "small": True}]


asked = json.loads(sys.stdin.readline())
now = time.time()
notes = read_notes()
room = notes.get(asked["channel"]) or {"looks": None, "began": None}
answer = {}
if asked["why"] == "press":
    answer["say"] = press(room, asked["button"], asked["by"], now)
    if not asked.get("check"):
        notes[asked["channel"]] = room
        write_notes(notes)
answer["page"] = {"content": page(room, now)}
print(json.dumps(answer))
