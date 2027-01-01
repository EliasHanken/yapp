"""How long cargo takes until it compiles its first crate, and where that time goes.

  before-the-first-crate.py <name> [--src-away] [--fetch] [--log] [-- cargo's arguments…]
"""
import os, re, shutil, subprocess, sys, time

name, rest = sys.argv[1], sys.argv[2:]
more = rest[rest.index("--") + 1 :] if "--" in rest else []
home = os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cargo")
src = os.path.join(home, "registry", "src")


def unpacked():
    return sum(len(os.listdir(os.path.join(src, d))) for d in os.listdir(src)) if os.path.isdir(src) else 0


if "--src-away" in rest and os.path.isdir(src):
    shutil.rmtree(src)
there = unpacked()
env = dict(os.environ)
if "--log" in rest:
    env["CARGO_LOG"] = "cargo=debug"
start = time.time()
if "--fetch" in rest:
    subprocess.run(["cargo", "fetch", "--locked", "--target", "x86_64-pc-windows-msvc"], check=True, stderr=subprocess.DEVNULL)
    print(f"   fetch --locked: {time.time() - start:.1f} s", flush=True)
p = subprocess.Popen(
    ["cargo", "test", "--workspace", "--test", "new_databases", "--no-run", *more],
    env=env, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True, encoding="utf-8", errors="replace",
)
last, gaps, kinds, before = time.time(), [], {}, "start"
for line in p.stderr:
    now = time.time()
    line = re.sub(r"\x1b\[[\d;]*m", "", line).strip()
    kind = (re.findall(r"(cargo::[\w:]+)", line) or [line[:40]])[0]
    kinds[kind] = kinds.get(kind, 0) + now - last
    if now - last > 0.7:
        gaps.append((now - last, last - start, before[:170], line[:170]))
    last, before = now, line
    if re.match(r"(Compiling|Finished|error)", line):
        print(f"== {name}: {now - start:.1f} s until: {line[:60]}  (crates unpacked before: {there})", flush=True)
        break
p.kill()
p.wait()
for gap, at, a, b in gaps[:25]:
    print(f"   {gap:5.1f} s, from {at:.1f} s\n      after  {a}\n      before {b}")
if "--log" in rest:
    for kind, s in sorted(kinds.items(), key=lambda k: -k[1])[:12]:
        print(f"   {s:5.1f} s  {kind}")
print(f"   crates unpacked after: {unpacked()}", flush=True)
