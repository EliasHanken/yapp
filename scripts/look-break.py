#!/usr/bin/env python3
# A try: a plan with a mistake in it.
import importlib.util, json, pathlib, sys
spec = importlib.util.spec_from_file_location("s", "scripts/test-shares.py")
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
file = pathlib.Path("shares/plan.json"); w = json.loads(file.read_text()); w.pop("id")
if sys.argv[1] == "a test missing": print("taken out:", w["shares"][0][0]["tests"].pop())
if sys.argv[1] == "a test twice":
    print("twice:", w["shares"][0][0]["tests"][0]); w["shares"][1][0]["tests"].append(w["shares"][0][0]["tests"][0])
w["id"] = m.digest(w); file.write_text(json.dumps(w))
