"""How long each program of the last build took. Not for main."""
import glob, json, re
page = open(sorted(glob.glob("target/cargo-timings/cargo-timing-*.html"))[-1], encoding="utf-8").read()
units = json.loads(re.search(r"const UNIT_DATA = (\[.*?\]);\n", page, re.S)[1])
end = max(float(u["start"]) + float(u["duration"]) for u in units)
for u in sorted(units, key=lambda u: -float(u["duration"]))[:4]:
    print("==", u["name"], u["target"].strip(), "from", round(float(u["start"])), "took", round(float(u["duration"])))
print("== all", round(end), "s;", len(units), "crates and programs")
