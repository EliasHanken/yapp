#!/usr/bin/env python3
"""Prints the crates of third_party/ and every crate of others that has one below it.

Cargo compiles all of them again if the vendored ones are new, so the checks keep them
compiled together (.github/actions/cargo-setup). Goes by Cargo.lock, where a crate of the
repository has no source.
"""

import pathlib
import re
import subprocess

root = pathlib.Path(__file__).resolve().parent.parent
lock = (root / "Cargo.lock").read_text(encoding="utf-8")
manifests = subprocess.run(
    ["git", "ls-files", "third_party/*Cargo.toml"], cwd=root, check=True, capture_output=True, text=True
).stdout.split()
vendored = {
    name[1]
    for path in manifests
    if (name := re.search(r'^\[package\][^\[]*?^name = "([^"]+)"', (root / path).read_text(encoding="utf-8"), re.M | re.S))
}

needs, ours = {}, set()
for crate in lock.split("[[package]]")[1:]:
    name = re.search(r'^name = "([^"]+)"', crate, re.M)[1]
    below = re.search(r"^dependencies = \[(.*?)^\]", crate, re.M | re.S)
    needs.setdefault(name, set()).update(re.findall(r'"([^ "]+)', below[1]) if below else ())
    if "\nsource = " not in crate:
        ours.add(name)

found = vendored & needs.keys()
if not found:
    raise SystemExit("no crate of third_party/ is in Cargo.lock")
while more := {name for name, below in needs.items() if below & found} - found:
    found |= more
print("\n".join(sorted(found - (ours - vendored))))
