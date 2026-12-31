"""Two copies of YAPP in one call, on Linux without a screen.

What that shows and what not: docs/testing-on-screen.md, "A real call, without people".

run.py <steps> <app> <server program> <work folder>

DATABASE_URL and YAPP_MEDIA_* name an empty database and a LiveKit on this machine.
"""
import importlib
import sys
from pathlib import Path

from trial import Trial

STEPS = {"call": "call", "in-view": "in_view", "cost": "cost"}

if len(sys.argv) != 5 or sys.argv[1] not in STEPS:
    sys.exit(f"{__doc__}\nThe steps: {', '.join(STEPS)}")
app, program, work = (Path(p).resolve() for p in sys.argv[2:])
trial = Trial(app, program, work)
try:
    trial.furnish()
    importlib.import_module(STEPS[sys.argv[1]]).steps(trial)
    trial.keep("end")
finally:
    well = trial.end()
sys.exit(not well)
