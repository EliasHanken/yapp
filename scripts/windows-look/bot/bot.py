"""A bot for ../start-a-bot.txt, which looks what a bot leaves running and how its letters come out.

People write one of these to it: hello, start, slow, break.
"""

import json
import os
import subprocess
import sys
import time

COUNT = "count.txt"


def next_number():
    try:
        with open(COUNT, encoding="utf-8") as file:
            number = int(file.read()) + 1
    except FileNotFoundError:
        number = 1
    with open(COUNT + ".new", "w", encoding="utf-8") as file:
        file.write(str(number))
    os.replace(COUNT + ".new", COUNT)
    return number


def leave_running(*command):
    nothing = subprocess.DEVNULL
    subprocess.Popen(command, stdin=nothing, stdout=nothing, stderr=nothing)


asked = json.loads(sys.stdin.readline())
words = asked["text"].strip().lower()
if asked.get("check"):
    answer = "Write hello, start, slow or break."
else:
    print("Blåbær, ærlig talt: ÆØÅ ☕", file=sys.stderr)
    answer = f"Answer {next_number()}: hei på deg, æøå ☕"
    if words == "start":
        # Two programs that go on after this one: a console program of Windows', and Python.
        leave_running("ping", "-n", "600", "127.0.0.1")
        leave_running(sys.executable, "-c", "import time; time.sleep(600)")
        answer += ". Two programs go on."
    elif words == "slow":
        time.sleep(25)
    elif words == "break":
        raise ValueError("blåbærsyltetøyet mangler")
print(json.dumps({"say": answer}))
