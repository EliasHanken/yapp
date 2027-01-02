#!/usr/bin/env python3
"""Runs the tests a branch adds or changes 30 times each, half of them on a busy machine.

  scripts/try-changed-tests.py                    # against origin/main, what isn't committed too
  scripts/try-changed-tests.py --base main --times 100
  scripts/try-changed-tests.py --list             # only say which tests, and build nothing

A test that fails now and then costs everybody a round of checks, and is best found by who
wrote it. 30 times finds one that fails once in 14 nine times out of ten, but one that fails
once in 100 only every fourth time.

Which tests: those with a changed line in them. A changed helper in a file of tests counts for
all of that file's. A change to anything else counts for none: the ordinary run is for that.

"Busy" is a process for each processor that only counts, beside the tests. It ends with a list
of what failed and how often, and says so with its exit code. No test is tried again to turn
green. Ignored tests are left out, and a test that finds no media server passes without having
tried anything (YAPP_TEST_LIVEKIT_URL, docs/running.md), so that's said too.
"""

import argparse
import collections
import json
import multiprocessing
import os
import pathlib
import re
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
os.chdir(ROOT)
os.environ.setdefault("DATABASE_URL", "postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp")

ATTRIBUTE = re.compile(r"^\s*#\[(?:[a-z_]+::)*test\b")
FUNCTION = re.compile(r"^(\s*)(?:pub(?:\([a-z]+\))?\s+)?(?:async\s+)?fn\s+(\w+)")


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def changed_lines(base):
    """The changed files, and in each the numbers of its new or changed lines."""
    lines = collections.defaultdict(set)
    path = None
    for line in git("diff", "--unified=0", "--no-color", "--no-ext-diff", base, "--", "*.rs").splitlines():
        if line.startswith("+++ "):
            path = line[6:] if line.startswith("+++ b/") else None
        elif path and (hunk := re.match(r"@@ -\S+ \+(\d+)(?:,(\d+))? @@", line)):
            start, count = int(hunk[1]), int(hunk[2] or 1)
            # Lines only taken out: what's around the gap changed.
            lines[path].update(range(start, start + count) if count else (start, start + 1))
    for new in git("ls-files", "--others", "--exclude-standard", "--", "*.rs").splitlines():
        lines[new].update(range(1, 1 + len((ROOT / new).read_text().splitlines())))
    return {p: n for p, n in lines.items() if not p.startswith("third_party/")}


def tests_in(path):
    """Each test of a file: its name, its first line (with what's written above it), its last."""
    source = (ROOT / path).read_text().splitlines()
    found = []
    for at, line in enumerate(source):
        if not ATTRIBUTE.match(line):
            continue
        for first in range(at, len(source)):
            if head := FUNCTION.match(source[first]):
                break
        else:
            continue
        # rustfmt puts the last brace under the first letter of the function.
        last = next((i for i in range(first, len(source)) if source[i] == head[1] + "}"), len(source) - 1)
        above = at
        while above and re.match(r"\s*(///|#\[)", source[above - 1]):
            above -= 1
        found.append((head[2], above + 1, last + 1))
    return found


def is_file_of_tests(path):
    parts = pathlib.PurePath(path)
    return "tests" in parts.parts or bool(re.search(r"(^|_)tests?\.rs$", parts.name))


def picked(base):
    """{file: names of its tests to run}"""
    out = {}
    for path, lines in sorted(changed_lines(base).items()):
        if not (ROOT / path).exists():
            continue
        tests = tests_in(path)
        own = {n for n, first, last in tests if lines & set(range(first, last + 1))}
        inside = {i for _, first, last in tests for i in range(first, last + 1)}
        source = (ROOT / path).read_text().splitlines()
        helpers = [i for i in lines - inside if i <= len(source) and re.match(r"\s*[^\s/]", source[i - 1])]
        if helpers and is_file_of_tests(path):
            own = {n for n, _, _ in tests}
        if own:
            out[path] = own
        elif is_file_of_tests(path) and helpers and not tests and any(FUNCTION.match(line) for line in source):
            print(f"  {path} changed and has only helpers: run the tests that use it yourself")
    return out


def targets():
    """Every crate's folder, longest first, with its library, programs and test programs."""
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"], check=True, capture_output=True
        ).stdout
    )
    crates = [(pathlib.Path(p["manifest_path"]).parent.relative_to(ROOT).as_posix(), p) for p in meta["packages"]]
    return sorted(crates, key=lambda c: -len(c[0]))


def program_for(path, crates):
    """What to build for a file's tests: (crate, cargo's words for the program), and the
    start of its tests' names there."""
    folder, crate = next(c for c in crates if path.startswith(c[0] + "/"))
    inside = pathlib.PurePath(path).relative_to(folder)
    whole = (ROOT / path).as_posix()
    kinds = {t["src_path"]: t for t in crate["targets"]}
    module = [p for p in inside.with_suffix("").parts[1:] if p not in ("mod", "lib", "main")]
    if inside.parts[0] == "tests":
        if whole in kinds:
            return (crate["name"], ("--test", kinds[whole]["name"])), ""
        # In the program that has them all, or in a folder beside its own program.
        for name in ("all.rs", f"{inside.parts[1]}.rs", f"{inside.parts[1]}/main.rs"):
            if target := kinds.get((ROOT / folder / "tests" / name).as_posix()):
                own = target["src_path"].endswith("all.rs")
                return (crate["name"], ("--test", target["name"])), "::".join(module if own else module[1:])
        return None, ""
    if inside.parts[0] == "src":
        if whole in kinds and kinds[whole]["kind"] == ["bin"]:
            return (crate["name"], ("--bin", kinds[whole]["name"])), ""
        library = any("lib" in t["kind"] for t in crate["targets"])
        return (crate["name"], ("--lib",) if library else ("--bins",)), "::".join(module)
    return None, ""


def build(crate, what):
    built = subprocess.run(
        ["cargo", "test", "--locked", "-p", crate, *what, "--no-run", "--message-format=json-render-diagnostics"],
        stdout=subprocess.PIPE, text=True,
    )
    if built.returncode:
        sys.exit("try-changed-tests.py: it doesn't build")
    programs = []
    for line in built.stdout.splitlines():
        said = json.loads(line) if line.startswith("{") else {}
        if said.get("reason") == "compiler-artifact" and said["profile"]["test"] and said.get("executable"):
            programs.append((said["executable"], pathlib.Path(said["manifest_path"]).parent))
    return programs


def count(end):
    while not end.is_set():
        for _ in range(100_000):
            pass


def busy(processes):
    end = multiprocessing.Event()
    running = [multiprocessing.Process(target=count, args=(end,), daemon=True) for _ in range(processes)]
    for process in running:
        process.start()
    return end, running


def main():
    ask = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ask.add_argument("--base", default="origin/main")
    ask.add_argument("--times", type=int, default=30)
    ask.add_argument("--list", action="store_true")
    ask.add_argument("--limit", type=int, default=300, help="seconds one run of a program may take")
    ask.add_argument("--minutes", type=int, default=30, help="after which no new run starts")
    ask = ask.parse_args()
    if ask.times < 1:
        sys.exit("--times has to be 1 or more")

    files = picked(git("merge-base", ask.base, "HEAD").strip())
    crates = targets()
    wanted = collections.defaultdict(set)
    lost = []
    for path, names in files.items():
        program, module = program_for(path, crates)
        print(f"  {path}: {', '.join(sorted(names))}")
        if program:
            wanted[program].update((module, n) for n in names)
        else:
            lost.append(path)
    if not files:
        print("No test was added or changed.")
        return 0
    if ask.list:
        return 0

    began, failures, runs, unfinished = time.monotonic(), collections.Counter(), collections.Counter(), False
    skipped = set()
    for (crate, what), names in sorted(wanted.items()):
        found = set()
        for program, folder in build(crate, what):
            environment = os.environ | {"CARGO_MANIFEST_DIR": str(folder)}
            listed = [
                line[: -len(": test")]
                for line in subprocess.run(
                    [program, "--list", "--format", "terse"], check=True, capture_output=True, text=True, cwd=folder
                ).stdout.splitlines()
                if line.endswith(": test")
            ]
            ignored = {
                line[: -len(": test")]
                for line in subprocess.run(
                    [program, "--list", "--format", "terse", "--ignored"],
                    check=True, capture_output=True, text=True, cwd=folder,
                ).stdout.splitlines()
            }
            these = []
            for module, name in names:
                # A module in the file, such as `tests`, stands between the two.
                same = [
                    t for t in listed
                    if t.split("::")[-1] == name and (not module or t.startswith(module + "::"))
                ]
                if not same:
                    # A file that's a module by another name (`#[path]`): if no other test is called so.
                    same = [t for t in listed if t.split("::")[-1] == name]
                    same = same if len(same) == 1 else []
                if same:
                    found.add((module, name))
                these += same
            skipped.update(set(these) & ignored)
            these = sorted(set(these) - ignored)
            if not these:
                continue
            print(f"{crate} {' '.join(what)}: {len(these)} tests, {ask.times} times", flush=True)
            for turn in range(ask.times):
                if time.monotonic() - began > ask.minutes * 60:
                    unfinished = True
                    break
                end, running = busy(os.cpu_count() or 4) if turn % 2 else (None, [])
                try:
                    said = subprocess.run(
                        [program, "--exact", *these], cwd=folder, env=environment, timeout=ask.limit,
                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace",
                    )
                    output, stopped = said.stdout, said.returncode not in (0, 101)
                except subprocess.TimeoutExpired as late:
                    output, stopped = late.stdout or b"", True
                    if isinstance(output, bytes):
                        output = output.decode(errors="replace")
                finally:
                    if end:
                        end.set()
                        for process in running:
                            process.join()
                results = dict(re.findall(r"^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED)", output, re.M))
                red = [t for t in these if results.get(t) == "FAILED" or (stopped and t not in results)]
                if not stopped and len(results) != len(these):
                    sys.exit(f"try-changed-tests.py: {len(results)} of {len(these)} tests answered:\n{output[-2000:]}")
                for test in these:
                    runs[test] += 1
                for test in red:
                    failures[test] += 1
                if red and all(failures[t] == 1 for t in red):
                    print(f"  run {turn + 1}, {'busy' if turn % 2 else 'quiet'}:\n{output[-3000:]}", flush=True)
        lost += [f"{module}::{name} ({crate})" for module, name in sorted(names - found)]

    print()
    for test in sorted(failures):
        print(f"FAILED {failures[test]} of {runs[test]} times: {test}")
    for test in sorted(skipped):
        print(f"not run, it's ignored: {test}")
    for name in lost:
        print(f"not found, so not run: {name}")
    if unfinished:
        print(f"stopped after {ask.minutes} minutes: not every test ran {ask.times} times")
    if not os.environ.get("YAPP_TEST_LIVEKIT_URL") and any(c == "yapp-media-livekit" for c, _ in wanted):
        print("no media server (YAPP_TEST_LIVEKIT_URL): the tests that call through one tried nothing")
    if failures or lost or unfinished:
        return 1
    print(f"{len(runs)} {'test' if len(runs) == 1 else 'tests'}, {ask.times} times, never red, in {time.monotonic() - began:.0f} s.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
