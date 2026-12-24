"""Prints what macOS wrote down about crashes of the game window since it was built: the reason
and the thread it happened on. On GitHub this is the only way to see one."""

import json
import pathlib
import subprocess
import sys
import time

from window import PROGRAM

REPORTS = pathlib.Path.home() / "Library/Logs/DiagnosticReports"


def named(image, frame):
    """The function of ours at `frame`: macOS names only its own."""
    start = image["base"]
    asked = ["atos", "-o", str(PROGRAM), "-l", hex(start), hex(start + frame["imageOffset"])]
    return subprocess.run(asked, capture_output=True, text=True, timeout=30).stdout.strip()


def tell(report):
    crash = json.loads(report.read_text().split("\n", 1)[1])
    print(f"\n== {report.name}")
    for what in ["exception", "termination", "asi", "lastExceptionBacktrace"]:
        if crash.get(what):
            print(f"{what}: {json.dumps(crash[what])[:1500]}")
    for thread in crash["threads"]:
        for frame in thread["frames"][:40] if thread.get("triggered") else []:
            image = crash["usedImages"][frame["imageIndex"]]
            ours = image.get("name") == PROGRAM.name
            print(f"  {image.get('name')}  {named(image, frame) if ours else frame.get('symbol')}"[:160])


def main():
    # macOS takes a few seconds to write one.
    time.sleep(10)
    built = PROGRAM.stat().st_mtime
    reports = [r for r in REPORTS.glob("yapp-game*.ips") if r.stat().st_mtime > built]
    print(f"{len(reports)} crash reports")
    # They're often all alike.
    for report in sorted(reports)[:5]:
        tell(report)


if __name__ == "__main__":
    sys.exit(main())
