#!/usr/bin/env python3
"""Runs the tests of one build on several machines, and proves that none was missed.

  scripts/test-shares.py plan <folder> <machines at most> <cargo test's arguments...>
  scripts/test-shares.py run <folder> <machine> <report>
  scripts/test-shares.py check <folder> <reports' folder>
  scripts/test-shares.py program <folder> <program> <its arguments...>

`plan` asks the build that's done which test programs there are and each program which tests
it has, and writes down which machine runs what (plan.json) and which files each machine needs
(files-<machine>.txt, and files-bad-network.txt for the calls over a bad network). The rest of
what tests use is the repository's, checked out in the same place.

`run` runs one machine's share and writes a report. A part of a program that says another
number of tests than it was given is a failure, whatever else it says.

`check` holds the reports against the plan. It fails if a test is in no share or in two, if a
share has no report, an empty one or one of another plan, or if anything failed. Of a share that
ran again, the newest report counts.

`program` runs one program of the plan by itself, with other arguments, for what isn't part of
the shares.

LEFT_OUT names crates whose tests aren't run (scripts/affected-tests.sh); the plan says so.
"""

import collections
import hashlib
import json
import os
import pathlib
import queue
import re
import shutil
import subprocess
import sys
import threading
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"

# About how many seconds a program takes, on Linux and on Windows (January 2027). It only
# decides how even the shares are: a program that isn't here counts by its tests. Those with a
# time here and enough tests are cut into a part for each machine.
SECONDS = {
    "yapp-gpui/lib": (380, 510),
    "yapp-media-livekit/lib": (520, 115),
    "yapp-server/test/server": (400, 700),
    "yapp-client-core/test/client_core": (265, 480),
    "yapp-agent/test/agent": (200, 1),
    "yapp-lab/test/seed": (87, 85),
    "yapp-app-content/test/sdk": (55, 50),
    "yapp-panel/lib": (36, 1),
    "yapp-media-livekit/test/media_livekit": (130, 25),
    "yapp-media-livekit/test/direct": (50, 1),
    "yapp-media-livekit/test/side_talk": (42, 1),
    "yapp-media-livekit/test/restart": (35, 1),
    "yapp-media-livekit/test/listen_together": (30, 1),
}
CUT_FROM = 40  # tests

# A machine takes a minute or two to be ready, so none is taken for less work than this.
WORTH = 200  # seconds

# This makes a machine's database ready (apps/server/tests/new_databases.rs), so all get it.
READY = "yapp-server/test/new_databases"

# They measure, one call at a time, on a machine of their own.
BAD_NETWORK = {f"yapp-media-livekit/test/{name}" for name in ("impaired", "share_impaired", "mouth_to_ear")}

READS_BACKTRACES = {"yapp-crash"}

# Windows takes no command longer than 32,767 characters, so a program's tests run there in
# pieces. Elsewhere it's one.
LONGEST = 32_000 if WINDOWS else 1_000_000

# The next piece begins when the last one has only this many tests left, or the other threads
# would have nothing to do until its slowest is through.
LAST = 2


def digest(what):
    return hashlib.sha256(json.dumps(what, sort_keys=True).encode()).hexdigest()[:16]


def fail(why):
    print(f"::error::{why}" if os.environ.get("GITHUB_ACTIONS") else why, file=sys.stderr)
    sys.exit(1)


# ---- plan --------------------------------------------------------------------------------


def built(arguments):
    """Cargo's messages about the test programs and the programs beside them."""
    done = subprocess.run(
        ["cargo", "test", *arguments, "--no-run", "--message-format=json"],
        cwd=ROOT, stdout=subprocess.PIPE, check=True,
    )
    for line in done.stdout.decode().splitlines():
        if line.startswith("{"):
            message = json.loads(line)
            if message.get("reason") == "compiler-artifact" and message.get("executable"):
                yield message


def environment(program):
    """What cargo gives a test program, from the names tests may ask for."""
    folder = ROOT / program["folder"]
    return {
        **os.environ,
        "RUST_TEST_THREADS": os.environ.get("RUST_TEST_THREADS", "8"),  # .cargo/config.toml
        "CARGO": shutil.which("cargo") or "cargo",
        "CARGO_MANIFEST_DIR": str(folder),
        "CARGO_MANIFEST_PATH": str(folder / "Cargo.toml"),
        "CARGO_PKG_NAME": program["crate"],
        "CARGO_PKG_VERSION": program["version"],
    }


def tests_of(name, program):
    """A program without Rust's own harness has to answer --list too, or its tests would run
    here, unseen and in no share."""
    said = subprocess.run(
        [str(ROOT / program["path"]), "--list"], cwd=ROOT / program["folder"], env=environment(program),
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    lines = said.stdout.decode(errors="replace").splitlines()
    if said.returncode:
        print("\n".join(lines), flush=True)
        fail(f"{name} --list ended with {said.returncode}: what it said is above")
    tests = [line[: -len(": test")] for line in lines if line.endswith(": test")]
    others = [line for line in lines if line.strip() and not line.endswith((": test", ": benchmark"))]
    if len(others) != 1 or not re.fullmatch(rf"{len(tests)} tests?, \d+ benchmarks?", others[0]):
        print("\n".join(lines), flush=True)
        fail(f"{name} doesn't list its tests when asked with --list: what it said is above")
    return sorted(tests)


def plan(folder, machines, arguments):
    crates = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
            cwd=ROOT, stdout=subprocess.PIPE, check=True,
        ).stdout
    )["packages"]
    crates = {pathlib.Path(c["manifest_path"]).resolve(): c for c in crates}
    left_out = set(os.environ.get("LEFT_OUT", "").split())
    programs, helpers = {}, collections.defaultdict(set)
    for message in built(arguments):
        manifest = pathlib.Path(message["manifest_path"]).resolve()
        crate, target = crates[manifest], message["target"]
        path = pathlib.Path(message["executable"]).resolve().relative_to(ROOT).as_posix()
        if not message["profile"]["test"]:
            helpers[crate["name"]].add(path)
            continue
        kind = "lib" if "lib" in target["kind"] or "rlib" in target["kind"] else target["kind"][0]
        name = f"{crate['name']}/{kind}" + ("" if kind == "lib" else f"/{target['name']}")
        if name in programs:
            fail(f"two programs are called {name}")
        programs[name] = {
            "crate": crate["name"], "version": crate["version"],
            "folder": manifest.parent.relative_to(ROOT).as_posix(), "path": path,
        }
    if not programs:
        fail("the build has no test programs")
    for name, program in programs.items():
        program["tests"] = tests_of(name, program)
        if len(set(program["tests"])) != len(program["tests"]):
            fail(f"{name} has two tests of one name")

    # The parts, the longest first, each to the machine that has the least to do.
    parts = []
    runs = {
        name: SECONDS.get(name, (0, 0))[WINDOWS] or 1 + len(program["tests"]) / 50
        for name, program in programs.items() if program["tests"] and program["crate"] not in left_out
    }
    machines = max(1, min(machines, len(runs), round(sum(runs.values()) / WORTH)))
    for name, seconds in runs.items():
        tests = programs[name]["tests"]
        pieces = machines if name in SECONDS and len(tests) >= CUT_FROM else 1
        for i in range(pieces):
            some = tests[i::pieces]
            parts.append({"program": name, "tests": some, "whole": pieces == 1, "seconds": seconds / pieces})
    parts.sort(key=lambda p: (-p["seconds"], p["program"]))
    shares = [[] for _ in range(machines)]
    for part in parts:
        min(shares, key=lambda s: sum(p["seconds"] for p in s)).append(part)

    whole = {
        "build": f"{os.environ.get('GITHUB_SHA', '')} {os.environ.get('GITHUB_RUN_ID', '')} "
                 f"{os.environ.get('GITHUB_RUN_ATTEMPT', '')}",
        "system": os.environ.get("RUNNER_OS", os.name),
        "programs": programs, "left_out": sorted(left_out), "shares": shares,
    }
    whole["id"] = digest(whole)
    prove(whole)
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "plan.json").write_text(json.dumps(whole), encoding="utf-8")

    needed = {str(i): {part["program"] for part in share} | {READY} for i, share in enumerate(shares, 1)}
    needed["bad-network"] = BAD_NETWORK
    size = 0
    for who, names in needed.items():
        names &= programs.keys()
        files = {programs[name]["path"] for name in names}
        files |= {file for name in names for file in helpers[programs[name]["crate"]]}
        # On Windows the functions' names in a backtrace are in a file beside the program. They'd
        # be two thirds of all there is to send, so only the tests that read backtraces get them.
        for name in names:
            beside = pathlib.Path(programs[name]["path"]).with_suffix(".pdb")
            if programs[name]["crate"] in READS_BACKTRACES and (ROOT / beside).is_file():
                files.add(beside.as_posix())
        (folder / f"files-{who}.txt").write_bytes("".join(f + "\n" for f in sorted(files)).encode())
        size += sum((ROOT / f).stat().st_size for f in files) / 1e6
    if out := os.environ.get("GITHUB_OUTPUT"):
        with open(out, "a", encoding="utf-8") as output:
            output.write(f"machines={json.dumps(list(range(1, machines + 1)))}\n")
    print(f"{len(programs)} programs, {sum(len(p['tests']) for p in programs.values())} tests; "
          f"{size:.0f} MB for the machines")
    for i, share in enumerate(shares, 1):
        print(f"machine {i}: {sum(len(p['tests']) for p in share)} tests, {len(share)} parts, "
              f"about {sum(p['seconds'] for p in share):.0f} s")
    for name in sorted(left_out):
        print(f"left out: the change can't break the tests of {name}")


def prove(whole):
    """Every test of the build is in exactly one share, but for the crates left out."""
    there = collections.Counter(
        (part["program"], test) for share in whole["shares"] for part in share for test in part["tests"]
    )
    wanted = {
        (name, test) for name, program in whole["programs"].items()
        if program["crate"] not in whole["left_out"] for test in program["tests"]
    }
    twice = [t for t, n in there.items() if n > 1]
    missing, unknown = wanted - set(there), set(there) - wanted
    for what, which in (("in two shares", twice), ("in no share", missing), ("in no program", unknown)):
        if which:
            fail(f"{len(which)} tests are {what}, such as {sorted(which)[0]}")
    for i, share in enumerate(whole["shares"], 1):
        if not share:
            fail(f"machine {i} has nothing to run: take fewer machines")
    return len(wanted)


# ---- run ---------------------------------------------------------------------------------

DONE = re.compile(rb"test .* \.\.\. (ok|FAILED|ignored)")
RESULT = re.compile(rb"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured;")


def chunks(tests, room):
    chunk, length = [], 0
    for test in tests:
        if chunk and length + len(test) + 1 > room:
            yield chunk
            chunk, length = [], 0
        chunk.append(test)
        length += len(test) + 1
    yield chunk


class Piece:
    """Some of a program's tests, running. What it says waits in `lines`, and ends with None."""

    def __init__(self, command, program, wanted):
        self.wanted, self.left, self.ran, self.lines = wanted, wanted, 0, queue.SimpleQueue()
        self.running = subprocess.Popen(
            command, cwd=ROOT / program["folder"], env=environment(program),
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        threading.Thread(target=self.listen, daemon=True).start()

    def listen(self):
        for line in self.running.stdout:
            self.lines.put(line)
        self.lines.put(None)


def run_part(whole, part):
    """Runs one part, with its output as it comes, one piece's after the other's; what's wrong
    with it, and how many ran."""
    program = whole["programs"][part["program"]]
    began, wrong, counted = time.monotonic(), [], 0
    command = [str(ROOT / program["path"])]
    if part["whole"]:
        commands = [(command, len(part["tests"]))]
    else:
        command += ["-Z", "unstable-options", "--report-time", "--exact"]
        room = LONGEST - len(subprocess.list2cmdline(command))
        commands = [([*command, *some], len(some)) for some in chunks(part["tests"], room)]
    pieces = (Piece(command, program, wanted) for command, wanted in commands)  # begins when asked for
    piece = next(pieces)
    while piece:
        following = None
        for line in iter(piece.lines.get, None):
            sys.stdout.buffer.write(line)
            sys.stdout.buffer.flush()
            if result := RESULT.search(line):
                piece.ran = sum(map(int, result.groups()))
            piece.left -= bool(DONE.match(line))
            if piece.left <= LAST and not following:
                following = next(pieces, None)
        counted += piece.ran
        if piece.ran != piece.wanted:
            wrong.append(f"{piece.ran} tests of {piece.wanted} ran")
        if piece.running.wait():
            wrong.append(f"it ended with {piece.running.returncode}")
        piece = following or next(pieces, None)
    return wrong, counted, time.monotonic() - began


def ready():
    """Folders that cargo makes, for the tests that write there."""
    (ROOT / "target" / "tmp").mkdir(parents=True, exist_ok=True)


def run(folder, machine, report):
    ready()
    whole = json.loads((folder / "plan.json").read_text(encoding="utf-8"))
    share = whole["shares"][machine - 1]
    parts, bad = [], []

    began = time.monotonic()
    for part in share:
        print(f"\n==== {part['program']}, {len(part['tests'])} tests", flush=True)
        wrong, counted, seconds = run_part(whole, part)
        parts.append({"program": part["program"], "of": digest(part["tests"]), "ran": counted,
                      "seconds": round(seconds, 1), "wrong": wrong})
        if wrong:
            bad.append(f"{part['program']}: {', '.join(wrong)}")
            print(f"\n==== FAILED {bad[-1]}", flush=True)
    report.parent.mkdir(parents=True, exist_ok=True)
    report.write_text(json.dumps({
        "plan": whole["id"], "machine": machine, "parts": parts,
        "attempt": int(os.environ.get("GITHUB_RUN_ATTEMPT", "1")),
    }), encoding="utf-8")
    print(f"\nmachine {machine}: {sum(p['ran'] for p in parts)} tests in {time.monotonic() - began:.0f} s")
    for part in sorted(parts, key=lambda p: -p["seconds"])[:12]:
        print(f"  {part['seconds']:6.0f} s  {part['program']}, {part['ran']} tests")
    if bad:
        fail("failed: " + "; ".join(bad))


def program(folder, name, arguments):
    ready()
    programs = json.loads((folder / "plan.json").read_text(encoding="utf-8"))["programs"]
    if name not in programs:
        fail(f"the build has no {name}")
    one = programs[name]
    command = [str(ROOT / one["path"]), *arguments]
    sys.exit(subprocess.run(command, cwd=ROOT / one["folder"], env=environment(one)).returncode)


# ---- check -------------------------------------------------------------------------------


def check(folder, reports):
    whole = json.loads((folder / "plan.json").read_text(encoding="utf-8"))
    claimed = whole.pop("id")
    if digest(whole) != claimed:
        fail("the plan isn't as it was written")
    wanted = prove(whole)
    newest = {}
    for file in sorted(reports.rglob("*.json")):
        report = json.loads(file.read_text(encoding="utf-8"))
        if report.get("plan") == claimed:
            before = newest.get(report["machine"])
            if before is None or report["attempt"] > before["attempt"]:
                newest[report["machine"]] = report
    ran = 0
    for machine, share in enumerate(whole["shares"], 1):
        report = newest.get(machine)
        if report is None:
            fail(f"machine {machine} has no report for this plan: its {len(share)} parts never ran")
        done = collections.Counter((p["program"], p["of"], p["ran"]) for p in report["parts"])
        planned = collections.Counter((p["program"], digest(p["tests"]), len(p["tests"])) for p in share)
        if done != planned:
            fail(f"machine {machine} ran something else than its share: {sorted((planned - done) or (done - planned))[0]}")
        wrong = [f"{p['program']}: {', '.join(p['wrong'])}" for p in report["parts"] if p["wrong"]]
        if wrong:
            fail(f"machine {machine}: {'; '.join(wrong)}")
        ran += sum(p["ran"] for p in report["parts"])
    if ran != wanted:
        fail(f"{ran} tests ran, {wanted} are in the build")
    print(f"all {wanted} tests ran once, on {len(whole['shares'])} machines")
    for name in whole["left_out"]:
        print(f"left out: the change can't break the tests of {name}")


def main(words):
    if len(words) >= 4 and words[0] == "plan":
        plan(pathlib.Path(words[1]), int(words[2]), words[3:])
    elif len(words) == 4 and words[0] == "run":
        run(pathlib.Path(words[1]), int(words[2]), pathlib.Path(words[3]))
    elif len(words) == 3 and words[0] == "check":
        check(pathlib.Path(words[1]), pathlib.Path(words[2]))
    elif len(words) >= 3 and words[0] == "program":
        program(pathlib.Path(words[1]), words[2], words[3:])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
