"""A small shop's shelf: what's left of each thing, for how long, and what sold today.

This shop is a pretend one: this program makes up what sells and keeps it in its notes. For a
real one, ask your till in `sell`, and leave out the rest of that part.

It only looks. Ordering more is a promise to somebody outside, so it isn't a button here: it
waits until YAPP can ask a person for a yes.
"""

import json
import os
import sys
import time
from datetime import date, datetime, timedelta

NOTES = "notes.json"
DAY = 24 * 60 * 60
PRETEND = "A pretend shop: this program makes up what sells."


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


# ---- The pretend shop ----

# What's on the shelf: its name, how many a full shelf holds, and what one costs in kroner.
SHELF = {
    "mugs": ("Blue mugs", 75, 149),
    "towels": ("Tea towels", 66, 89),
    "posters": ("Lantern posters", 60, 120),
}
# What sells in a day, one after another at the same pace, and then from the first again.
SELLS = """
    towels posters towels mugs towels posters towels
    posters towels posters mugs towels posters towels
""".split()
STEP = DAY / len(SELLS)
A_USUAL_DAY = sum(SHELF[thing][2] for thing in SELLS)


def first(now):
    """The shelf when somebody looks for the first time, near the end of a good day."""
    today = date.fromtimestamp(now)
    days = {str(today - timedelta(days=ago)): A_USUAL_DAY for ago in range(1, 7)}
    days[str(today - timedelta(days=7))] = A_USUAL_DAY - 412
    return {
        # Until when it's known what sold, and which of `SELLS` is next.
        "sold_until": now,
        "next": 0,
        "left": {"mugs": 6, "towels": 41, "posters": 18},
        # Today, and what the days before it brought in.
        "day": str(today),
        "sold": len(SELLS),
        "money": A_USUAL_DAY,
        "days": days,
    }


def sell(shop, now):
    """Everything that sold since the last time."""
    while shop["sold_until"] + STEP <= now:
        shop["sold_until"] += STEP
        new_day(shop, date.fromtimestamp(shop["sold_until"]))
        thing = SELLS[shop["next"] % len(SELLS)]
        shop["next"] = (shop["next"] + 1) % len(SELLS)
        if shop["left"][thing] == 0:
            # Nobody could buy one, and then the van came.
            shop["left"][thing] = SHELF[thing][1]
            continue
        shop["left"][thing] -= 1
        shop["sold"] += 1
        shop["money"] += SHELF[thing][2]
    new_day(shop, date.fromtimestamp(now))


def new_day(shop, today):
    if shop["day"] == str(today):
        return
    shop["days"][shop["day"]] = shop["money"]
    # A week is enough to compare with.
    week_ago = str(today - timedelta(days=7))
    shop["days"] = {day: money for day, money in shop["days"].items() if day >= week_ago}
    shop.update({"day": str(today), "sold": 0, "money": 0})


# ---- The page ----


def shelf_row(thing, left):
    name, full, _ = SHELF[thing]
    share = 100 * left // full
    row = {"id": thing, "icon": "box", "title": name, "bar": share}
    if left == 0:
        return dict(row, value="Sold out", note="The van brings more", tone="bad")
    row["value"] = str(left) + " left"
    if share >= 33:
        return dict(row, tone="good")
    if share >= 10:
        return dict(row, tone="warning")
    days = max(1, round(left / SELLS.count(thing)))
    how_long = "1 day" if days == 1 else str(days) + " days"
    return dict(row, note="About " + how_long + ", at this pace", tone="bad")


def sold_row(shop):
    row = {"id": "sold", "icon": "money", "title": "Sold today", "value": str(shop["sold"])}
    week_ago = date.fromisoformat(shop["day"]) - timedelta(days=7)
    then = shop["days"].get(str(week_ago))
    if then is None:
        return row
    more = shop["money"] - then
    last = " last " + week_ago.strftime("%A")
    if more == 0:
        return dict(row, note="As much as" + last)
    if more > 0:
        return dict(row, note=str(more) + " kr more than" + last)
    # The day isn't over.
    return dict(row, note=str(-more) + " kr less than" + last + ", so far")


def page(shop):
    rows = [shelf_row(thing, shop["left"][thing]) for thing in SHELF]
    return [
        {"type": "rows", "rows": rows + [sold_row(shop)]},
        {"type": "text", "text": PRETEND, "small": True},
    ]


asked = json.loads(sys.stdin.readline())
now = time.time()
shop = read_notes() or first(now)
sell(shop, now)
if not asked.get("check"):
    write_notes(shop)
print(json.dumps({"page": {"content": page(shop)}}))
