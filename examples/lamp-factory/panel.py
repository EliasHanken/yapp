"""The ten who lit the most lamps. It writes their numbers, and YAPP puts the names there."""

import json
import sys

import factory

sys.stdin.readline()  # Why it's asked. The list is the same each time.
players = sorted(factory.read().items(), key=lambda one: one[1]["lit"], reverse=True)
best = [(number, player["lit"]) for number, player in players if player["lit"]][:10]

content = [{"type": "heading", "text": "Most lamps lit"}]
if best:
    rows = [
        {"id": str(place), "lead": str(place), "person": number, "value": f"{lit:,} lamps"}
        for place, (number, lit) in enumerate(best, 1)
    ]
    content.append({"type": "rows", "rows": rows})
    under = "Only people who let the game know them are on the list."
else:
    under = "Nobody yet. Play Lamp Factory, and say yes when it asks to know you."
content.append({"type": "text", "text": under})
print(json.dumps({"page": {"content": content}}))
