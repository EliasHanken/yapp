"""Writes the call engine's tests, ignored ones marked, as file::test. Not for main."""
import json, re, subprocess, sys
meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"], capture_output=True, text=True, check=True).stdout)
crate = next(p for p in meta["packages"] if p["name"] == "yapp-media-livekit")
names = [t["name"] for t in crate["targets"] if t["kind"] == ["test"]]
out = subprocess.run(["cargo", "test", "--workspace", *[a for n in names for a in ("--test", n)], "--no-run", "--message-format=json"], stdout=subprocess.PIPE, text=True, check=True).stdout
lines = set()
for line in out.splitlines():
    m = json.loads(line) if line.startswith("{") else {}
    if m.get("executable") and m["target"]["kind"] == ["test"] and m["package_id"] == crate["id"]:
        name = m["target"]["name"]
        for ignored in (False, True):
            said = subprocess.run([m["executable"], "--list", *(["--ignored"] if ignored else [])], capture_output=True, text=True, cwd="crates/media-livekit").stdout
            for test in re.findall(r"^(\S.*): test$", said, re.M):
                lines.add((test if name == "media_livekit" else f"{name}::{test}") + (" (ignored)" if ignored else ""))
open(sys.argv[1], "w").write("".join(f"{l}\n" for l in sorted(lines)))
print(len(names), "programs,", len(lines), "lines", flush=True)
