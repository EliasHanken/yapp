#!/usr/bin/env python3
"""What YAPP is built with, by whom, and under which licence.

  scripts/licences.py          writes crates/licences/built-in.txt and crates/licences/texts/
  scripts/licences.py --check  changes nothing, and fails if they aren't what's built in, or
                               if something is built in without the text of its licence
  scripts/licences.py --count  says how often each licence occurs
  scripts/licences.py --file server-linux
                               prints the file that goes along with the server, as it's listed
                               now. So for agent-linux, agent-macos and agent-windows

The crates are what cargo builds into each program of PROGRAMS, for each system it's released
for; their texts come from the crates themselves. What isn't a crate, and what a crate leaves
out, is written by hand in crates/licences/by-hand.toml.

It asks the network only for crates of another system that were never fetched here. Without a
network those keep the lines they have, and it says so: CI has them all.

Standard library only, and Python 3.9, which macOS brings.
"""

import collections
import concurrent.futures
import fnmatch
import hashlib
import html
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
HOME = "crates/licences"
LIST = ROOT / HOME / "built-in.txt"
TEXTS = ROOT / HOME / "texts"
BY_HAND = ROOT / HOME / "by-hand.toml"

MACOS = ("macos", "aarch64-apple-darwin")
WINDOWS = ("windows", "x86_64-pc-windows-msvc")
LINUX = ("linux", "x86_64-unknown-linux-gnu")
LINUX_ARM = ("linux", "aarch64-unknown-linux-gnu")

# What people get, and for which systems. Packages in one list are built together. Features are
# the packages' own: a release for macOS leaves `runtime-shaders` out, which has no crates.
PROGRAMS = {
    "app": [
        (["yapp-desktop", "yapp-term"], [MACOS, WINDOWS, LINUX]),
        (["yapp-game"], [MACOS, WINDOWS]),
        (["yapp-panel"], [MACOS, WINDOWS, LINUX]),
    ],
    "server": [(["yapp-server"], [LINUX, LINUX_ARM])],
    "agent": [(["yapp-agent"], [MACOS, WINDOWS, LINUX])],
}
# Where releases are built: a package built there that isn't above fails the check.
RELEASES = [
    ".github/workflows/desktop-release.yml",
    ".github/workflows/server-release.yml",
    "scripts/release-macos.sh",
]

# Files that may be somebody else's work: each is named in by-hand.toml. So are licence files.
KINDS = (
    "ttf otf woff woff2 ttc wav ogg mp3 flac opus onnx tflite gz zip zst xz bin dat "
    "png jpg jpeg gif webp svg ico icns wasm js mjs css"
).split()
WATCHED = ("apps/", "crates/", "games/", "packaging/")
NOT_WATCHED = re.compile(r"/(tests?|examples|benches|trial)/")
LICENCE_FILE = re.compile(r"(?i)^(un)?(licen[cs]es?|copying|copyright|notice|patents|authors|third[-_ ]?party)(?![a-z])")
CODE = (".rs", ".c", ".h", ".cc", ".cpp", ".py", ".go", ".js", ".toml", ".patch", ".html")
# Folders of a crate that aren't built into anything.
ASIDE = {"tests", "test", "examples", "example", "benches", "bench", "docs", "doc", "fuzz", "ci", "book"}

FIELDS = ("name", "version", "by", "licence", "where", "source", "note", "steps", "texts")
# Between two steps in the list.
NEXT = " ¶ "
Row = collections.namedtuple("Row", FIELDS)

problems = []
remarks = []


def problem(text):
    if text not in problems:
        problems.append(text)


# ── Texts ────────────────────────────────────────────────────────────────────────────────


def tidy(data):
    """A text the same on every system: line ends, spaces at a line's end, empty lines around."""
    if isinstance(data, bytes):
        try:
            data = data.decode("utf-8-sig")
        except UnicodeDecodeError:
            data = data.decode("latin-1")
    data = data.replace("\r\n", "\n").replace("\r", "\n").replace("\f", "\n")
    return "\n".join(line.rstrip() for line in data.split("\n")).strip("\n") + "\n"


def name_of(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()[:16]


def read_text(path):
    return tidy((ROOT / path).read_bytes())


# What a licence says that no other does. Only whole texts count: a line that names a licence
# and points elsewhere isn't one.
SAYS = {
    "0BSD": r"permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby granted\. the software",
    "AGPL-3.0-only": r"gnu affero general public license version 3.{0,4000}terms and conditions",
    "Apache-2.0": r"apache license,? version 2\.0.{0,300}terms and conditions for use, reproduction",
    "BSD-2-Clause": r"redistributions? of source code must retain.*redistributions? in binary form must",
    "BSD-3-Clause": r"redistributions? of source code must retain.*(endorse or promote|neither the names? )",
    "BSL-1.0": r"boost software license - version 1\.0.*permission is hereby granted",
    "BlueOak-1.0.0": r"blue oak model license.*each contributor licenses you",
    "CC-BY-4.0": r"creative commons attribution 4\.0 international.*section 1",
    "CC0-1.0": r"cc0 1\.0 universal.*(waiver|statement of purpose)",
    "FTL": r"the freetype project license.*redistribution",
    "GPL": r"gnu general public license version [23],.*terms and conditions",
    "ISC": r"permission to use, copy, modify, (and/or|and) distribute this software for any purpose with or without fee is hereby granted, provided",
    "LGPL-2.1-or-later": r"gnu lesser general public license version 2\.1.*terms and conditions for copying",
    "LLVM-exception": r"llvm exceptions to the apache 2\.0 license.*object form",
    "MIT": r"permission is hereby granted, free of charge.*this permission notice shall be included",
    "MIT-0": r"permission is hereby granted, free of charge.{0,400}to permit persons to whom the software is furnished to do so\.",
    "MPL-2.0": r"mozilla public license,? version 2\.0.*source code form",
    "Unicode-3.0": r"unicode license v3.*permission is hereby granted",
    "Unlicense": r"this is free and unencumbered software released into the public domain",
    "Zlib": r"provided 'as-is', without any express or implied warranty.*origin of this software must not be misrepresented",
}
# Whoever passes these on owes more than the text, so a crate mustn't bring them in unsaid.
ASK_MORE = ("AGPL", "GPL", "LGPL", "MPL")
SAYS = {name: re.compile(words, re.S) for name, words in SAYS.items()}


def licences_in(text):
    flat = re.sub(r"[\s*#/|>]+", " ", text.lower().replace("’", "'").replace("‘", "'").replace("“", '"').replace("”", '"'))
    flat = flat.replace("and / or", "and/or").replace("and or distribute", "and/or distribute")
    return {name for name, words in SAYS.items() if words.search(flat)}


def covered(expression, found):
    """Whether the texts found are enough for what an SPDX expression asks."""
    words = re.findall(r"[()]|[^\s()]+", expression.replace("/", " OR "))

    def either():
        good = both()
        while words and words[0] == "OR":
            words.pop(0)
            good = both() or good
        return good

    def both():
        good = one()
        while words and words[0] == "AND":
            words.pop(0)
            good = one() and good
        return good

    def one():
        word = words.pop(0) if words else ""
        if word == "(":
            good = either()
            if words:
                words.pop(0)
            return good
        good = word in found or word.replace("-only", "-or-later") in found
        if words and words[0] == "WITH":
            words.pop(0)
            good = words.pop(0) in found and good
        return good

    return either()


# ── What's written by hand ───────────────────────────────────────────────────────────────


def read_by_hand():
    """The little of TOML by-hand.toml needs: tables in lists, texts and lists of texts.

    Python has a reader of its own only since 3.11; where there is one, it must agree."""
    source = tidy(BY_HAND.read_bytes())
    found = collections.defaultdict(list)
    table = None
    lines = iter(enumerate(source.split("\n"), 1))
    for number, line in lines:
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        head = re.fullmatch(r"\[\[(\w+)\]\]", line)
        if head:
            table = {}
            found[head[1]].append(table)
            continue
        pair = re.fullmatch(r"(\w+) = (.*)", line)
        if not pair or table is None:
            sys.exit(f"by-hand.toml, line {number}: can't read \"{line}\"")
        key, value = pair[1], pair[2]
        if value.startswith("["):
            while not value.endswith("]"):
                value += " " + next(lines)[1].strip()
            table[key] = re.findall(r'"([^"]*)"', value)
        else:
            table[key] = re.fullmatch(r'"([^"\\]*)"', value)[1]
    try:
        import tomllib
    except ImportError:
        pass
    else:
        if tomllib.loads(source) != dict(found):
            sys.exit("by-hand.toml: this script doesn't read it as TOML does; keep to what's there")
    return found


# ── The crates ───────────────────────────────────────────────────────────────────────────


# What cargo says when a crate it was told not to fetch is missing.
NOT_FETCHED = "--offline was specified"


def cargo_tree(packages, target):
    """What cargo builds into these packages, as (name, version, folder or "", licence, address).

    None if it's never been fetched here and can't be now. Anything else cargo can't do, such as
    reading a Cargo.lock that's out of date, ends the script."""
    command = ["cargo", "tree", "--color", "never", "--locked", "--target", target]
    command += ["-e", "normal,no-proc-macro"]
    command += ["--prefix", "none", "-f", "{p}|{l}|{r}"]
    for package in packages:
        command += ["-p", package]
    # One more try is enough: without a network the default keeps people waiting.
    tried = os.environ | {"CARGO_NET_RETRY": "1"}
    done = subprocess.run(command + ["--offline"], cwd=ROOT, capture_output=True, encoding="utf-8")
    if done.returncode and NOT_FETCHED in done.stderr:
        done = subprocess.run(command, cwd=ROOT, capture_output=True, encoding="utf-8", env=tried)
        if done.returncode:
            return None
    if done.returncode:
        sys.exit(f"{' '.join(command)}:\n{done.stderr.strip()}")
    crates = set()
    for line in done.stdout.splitlines():
        if not line:
            continue
        package, licence, address = re.sub(r" \(\*\)$", "", line).split("|")
        name, version, folder = re.fullmatch(r"(\S+) v(\S+)(?: \((.*)\))?", package).groups()
        crates.add((name, version, folder or "", licence, address.strip()))
    return crates


def ask_cargo():
    """Each crate and the places it's built into, and the places cargo couldn't tell of."""
    jobs = [
        (packages, target, f"{program}-{system}")
        for program, builds in PROGRAMS.items()
        for packages, systems in builds
        for system, target in systems
    ]
    with concurrent.futures.ThreadPoolExecutor() as pool:
        answers = list(pool.map(lambda job: cargo_tree(job[0], job[1]), jobs))
    crates = collections.defaultdict(set)
    unknown = set()
    for (_, _, place), found in zip(jobs, answers):
        if found is None:
            unknown.add(place)
        for crate in found or ():
            crates[crate].add(place)
    if unknown and not crates:
        sys.exit("no crate was ever fetched here, and there's no network: build something first")
    return crates, unknown


def folder_of(name, version, folder):
    """Where a crate's source is on this computer: None if it isn't."""
    if folder:
        return pathlib.Path(folder)
    home = pathlib.Path(os.environ.get("CARGO_HOME") or pathlib.Path.home() / ".cargo")
    for registry in sorted((home / "registry/src").glob("*")):
        if (registry / f"{name}-{version}").is_dir():
            return registry / f"{name}-{version}"
    return None


def licence_files(folder):
    """A crate's licence files, its own first, then those of what it carries in folders."""
    found = []
    for at, folders, files in os.walk(folder):
        here = pathlib.Path(at).relative_to(folder)
        folders[:] = sorted(f for f in folders if f.lower() not in ASIDE and f != "target")
        in_licences = re.fullmatch(r"(?i)licen[cs]es?", here.name)
        for name in files:
            if not name.endswith(CODE) and (LICENCE_FILE.match(name) or in_licences):
                found.append((len(here.parts), (here / name).as_posix()))
    return [path for _, path in sorted(found)]


def makers(folder, address):
    """Who made a crate: its `authors`, or else whose repository it is."""
    manifest = tidy((folder / "Cargo.toml").read_bytes())
    authors = re.search(r"(?ms)^authors = \[(.*?)\]", manifest)
    names = re.findall(r'"([^"]*)"', authors[1]) if authors else []
    names = [re.sub(r"\s*<[^>]*>?", "", name).strip() for name in names]
    names = [name for name in names if name and "@" not in name]
    if names:
        return ", ".join(names[:4]) + (" and others" if len(names) > 4 else "")
    owner = re.match(r"https?://(?:www\.)?git(?:hub|lab)\.com/([^/]+)/", address)
    return owner[1] if owner else ""


# ── Rust's own library ───────────────────────────────────────────────────────────────────

# What of it is linked into programs: the crates in the toolchain's `lib` folder that aren't
# for tests or macros. Its notices leave four of them out: those are in by-hand.toml.
RUST_PARTS = "cfg-if gimli hashbrown libc memchr rustc-demangle windows-link".split()


def rust_library(channel):
    """The notices of Rust's library, as the toolchain brings them. None without them."""
    asked = subprocess.run(["rustc", "--print", "sysroot"], cwd=ROOT, capture_output=True, encoding="utf-8")
    docs = pathlib.Path(asked.stdout.strip()) / "share/doc/rust"
    page = docs / "COPYRIGHT-library.html"
    if asked.returncode or not page.is_file():
        return None
    page = tidy(page.read_bytes())

    def plain(part):
        lines = [line.strip() for line in html.unescape(re.sub(r"<[^>]+>", "", part)).split("\n")]
        return "\n".join(line for line in lines if line)

    start, end = page.index('id="in-tree-files"'), page.index('<h2 id="out-of-tree-dependencies"')
    parts = [f"The Rust standard library {channel}", plain(page[page.index(">", start) + 1 : end])]
    for licence in ("MIT", "Apache-2.0", "LLVM-exception", "Unicode-3.0"):
        parts.append(f"──── {licence} ────\n\n" + tidy((docs / "licenses" / f"{licence}.txt").read_bytes()))
    seen = set()
    for package in re.split(r"<h3>", page[end:])[1:]:
        title = html.unescape(package[: package.index("</h3>")]).replace("📦", "").strip()
        name = re.sub(r"-\d.*$", "", title)
        if name not in RUST_PARTS:
            continue
        seen.add(name)
        licence = plain(re.search(r"License:</b>(.*?)</p>", package, re.S)[1])
        notices = re.findall(r"<code>([^<]*)</code></summary>\s*<pre>(.*?)</pre>", package, re.S)
        # Under MIT, where there's a choice: the text of Apache-2.0 is above.
        notices = [n for n in notices if "APACHE" not in n[0].upper()] or notices
        parts.append(f"──── {title}: {licence} ────\n\n" + "\n".join(tidy(html.unescape(t)) for _, t in notices))
    for name in set(RUST_PARTS) - seen:
        problem(f"Rust {channel}'s library has no notice for {name} any more: look at RUST_PARTS in scripts/licences.py")
    return tidy("\n\n".join(parts))


# ── Putting it together ──────────────────────────────────────────────────────────────────


def read_list():
    rows = []
    if LIST.is_file():
        for line in tidy(LIST.read_bytes()).split("\n"):
            if line and not line.startswith("#"):
                rows.append(Row(*[field.strip() for field in line.split("|")]))
    return rows


def crate_rows(by_hand, old, texts):
    crates, unknown = ask_cargo()
    extra = {}
    for entry in by_hand["crate"]:
        for name in entry["names"]:
            extra[name] = entry
    used = set()
    rows = []
    places = collections.defaultdict(set)
    for (name, version, folder, licence, address), where in crates.items():
        if folder and "/third_party/" not in folder.replace("\\", "/"):
            continue  # ours
        places[name, version] |= where
        source = folder_of(name, version, folder)
        if source is None:
            problem(f"{name} {version}: its source isn't where cargo keeps it (CARGO_HOME)")
            continue
        refs = []
        found = set()

        def add(text, ref):
            if ref not in refs:
                refs.append(ref)
                found.update(licences_in(text))

        files = licence_files(source)
        entry_key = next((key for key in (f"{name} {version}", name) if key in extra), None)
        entry = extra.get(entry_key, {})
        address = address or entry.get("source", "")
        for path in files:
            text = tidy((source / path).read_bytes())
            if text.strip():
                texts[name_of(text)] = text
                add(text, name_of(text))
        alone = covered(licence, found)
        for path in entry.get("texts", ()):
            add(read_text(path), path)
        if entry:
            used.add(entry_key)
            if alone and "texts" in entry:
                problem(f"{name} {version}: brings its licence itself now; take it out of by-hand.toml")
        if not licence:
            problem(f"{name} {version}: says no licence in its Cargo.toml")
        elif not covered(licence, found):
            problem(
                f"{name} {version}: built in without a licence text. It says \"{licence}\""
                f" and brings {', '.join(files) or 'no text'} ({', '.join(sorted(found)) or 'nothing known'})."
                " Look in its repository, and add it to crates/licences/by-hand.toml"
            )
        unsaid = sorted(n for n in found if n.startswith(ASK_MORE) and n.split("-")[0] not in re.split(r"[^A-Z]", licence))
        if unsaid and "note" not in entry:
            problem(
                f"{name} {version}: says \"{licence}\", and has the text of {', '.join(unsaid)} in it."
                " See what of it is built in, and add a note about it to crates/licences/by-hand.toml"
            )
        rows.append([name, version, makers(source, address), licence.replace("/", " OR ").replace("  ", " "), where, address, entry.get("note", ""), "", refs])
    for key in sorted(set(extra) - used):
        if not unknown:
            problem(f"by-hand.toml: no crate \"{key}\" is built in; take it out")
    result = {}
    for row in rows:
        row[4] = set(places[row[0], row[1]])
        result[row[0], row[1]] = row
    if unknown:
        locked = set(re.findall(r'(?m)^name = "(.*)"\nversion = "(.*)"$', read_text("Cargo.lock")))
        for row in old:
            key, kept = (row.name, row.version), set(row.where.split()) & unknown
            if not kept or key not in locked:
                continue
            if key in result:
                result[key][4] |= kept
                continue
            result[key] = [*row[:4], kept, *row[5:8], row.texts.split()]
            for ref in row.texts.split():
                if (TEXTS / f"{ref}.txt").is_file():
                    texts[ref] = read_text(f"{HOME}/texts/{ref}.txt")
        remarks.append(
            "there's no network, and these systems' crates were never fetched here, so their lines"
            f" in the list are taken as they are: {', '.join(sorted(unknown))}. CI looks at them"
        )
    return [Row(*r[:4], " ".join(sorted(r[4])), *r[5:8], " ".join(r[8])) for r in result.values()]


def thing_rows(by_hand, crates):
    rows = []
    places = {f"{p}-{s}" for p, builds in PROGRAMS.items() for _, systems in builds for s, _ in systems}
    for entry in by_hand["thing"]:
        name = entry["name"]
        for place in set(entry["where"]) - places:
            problem(f"by-hand.toml, {name}: {place} is none of {', '.join(sorted(places))}")
        found = set()
        for path in entry["texts"]:
            if (ROOT / path).is_file():
                found |= licences_in(read_text(path))
            else:
                problem(f"by-hand.toml, {name}: there's no {path}")
        if not entry["texts"]:
            problem(f"{name}: built in without a licence text")
        expression = entry["licence"]
        # Terms of somebody's own, which have no name others know: read by a person.
        if not expression.startswith("LicenseRef-") and not covered(expression, found):
            problem(f"by-hand.toml, {name}: the texts aren't those of {expression} ({', '.join(sorted(found)) or 'nothing known'})")
        if "LGPL" in expression and not entry.get("steps"):
            problem(f"by-hand.toml, {name}: {expression} asks that people can change it: say how in steps")
        whole = entry.get("part_of") or entry.get("version", "")
        if "version_in" in entry and whole not in read_text(entry["version_in"]):
            problem(f"{entry['version_in']} doesn't name {whole} any more: look at the new one's licences, then change by-hand.toml")
        if "comes_with" in entry and entry["comes_with"] not in crates:
            problem(f"{name}: comes with {entry['comes_with']}, which isn't built in any more. Look at the new one's licence, then change by-hand.toml")
        rows.append(Row(name, entry.get("version", ""), entry["by"], expression, " ".join(sorted(entry["where"])), entry["source"], entry.get("note", ""), NEXT.join(entry.get("steps", [])), " ".join(entry["texts"])))
    return rows


def rust_row(old, texts):
    channel = re.search(r'channel = "(.*)"', read_text("rust-toolchain.toml"))[1]
    everywhere = {f"{p}-{s}" for p, builds in PROGRAMS.items() for _, systems in builds for s, _ in systems}
    text = rust_library(channel)
    name = "Rust's standard library"
    if text is None:
        row = next((row for row in old if row.name == name), None)
        if row is None or row.version != channel:
            problem(f"{name} {channel}: this toolchain came without its notices (share/doc/rust)")
        else:
            remarks.append("this toolchain has no notices of Rust's library: not looked at")
            texts[row.texts] = tidy((TEXTS / f"{row.texts}.txt").read_bytes())
        return [row] if row else []
    texts[name_of(text)] = text
    licence = "(MIT OR Apache-2.0) AND Apache-2.0 WITH LLVM-exception AND Unicode-3.0"
    if not covered(licence, licences_in(text)):
        problem(f"{name} {channel}: not all of its licences are in its notices")
    return [Row(name, channel, "The Rust Project Developers", licence, " ".join(sorted(everywhere)), "https://github.com/rust-lang/rust", "", "", name_of(text))]


def look_at_files(by_hand, rows):
    """Everything in the repository that may be somebody else's is named by hand."""
    listed = subprocess.run(["git", "ls-files", "-z"], cwd=ROOT, capture_output=True, check=True)
    files = listed.stdout.decode("utf-8").strip("\0").split("\0")
    named = []
    for entry in by_hand["thing"] + by_hand["ours"]:
        for pattern in entry.get("files", []):
            if not fnmatch.filter(files, pattern):
                problem(f"by-hand.toml: there's no {pattern} any more")
            named.append(pattern)
    texts = {path for row in rows for path in row.texts.split()}
    for path in files:
        name = path.rsplit("/", 1)[-1]
        somebodys = path.startswith(WATCHED) and not NOT_WATCHED.search(path) and path.rsplit(".", 1)[-1].lower() in KINDS
        if somebodys and not any(fnmatch.fnmatchcase(path, pattern) for pattern in named):
            problem(f"{path}: whose is it? Name it in crates/licences/by-hand.toml, with its licence or as our own")
        aside = path.startswith(("third_party/", "LICENSES/", HOME + "/")) or path.endswith(CODE) or NOT_WATCHED.search(path)
        if LICENCE_FILE.match(name) and not aside and path not in texts:
            problem(f"{path}: a licence nobody gets to read. Name it in crates/licences/by-hand.toml")
        if path.startswith(HOME + "/by-hand/") and path not in texts:
            problem(f"{path}: nothing in by-hand.toml uses it")
    for path in RELEASES:
        look_at_release(path, read_text(path))


def look_at_release(path, text):
    """Every program released there is in PROGRAMS. The app shows its licences in its settings;
    beside the others goes a file."""
    lines = [line for line in text.split("\n") if not line.strip().startswith("#")]
    released = {package for line in lines if "cargo build" in line for package in re.findall(r"-p (yapp-[a-z-]+)", line)}
    for program, builds in PROGRAMS.items():
        here = released & {package for packages, _ in builds for package in packages}
        released -= here
        if here and program != "app" and not any(f"licences.py --file {program}-" in line for line in lines):
            problem(f"{path} releases the {program} without its licences: put what scripts/licences.py --file prints beside it")
    for package in sorted(released):
        problem(f"{package} is released, and isn't in PROGRAMS in scripts/licences.py")


def beside(where, rows):
    """The file for a program that can't show its licences itself, such as `server-linux`."""
    places = {
        f"{program}-{system}"
        for program, builds in PROGRAMS.items() if program != "app"
        for _, systems in builds for system, _ in systems
    }
    if where not in places:
        sys.exit(f"{where or 'nothing'}: it's one of {', '.join(sorted(places))}")
    numbers = {}
    listed = []
    for row in rows:
        if where not in row.where.split():
            continue
        of_it = [str(numbers.setdefault(text, len(numbers) + 1)) for text in row.texts.split()]
        listed += ["", f"{row.name} {row.version}".strip()]
        listed += [f"  by {row.by}"] if row.by else []
        listed += [f"  {row.licence}: text{'s' if len(of_it) > 1 else ''} {', '.join(of_it)}"]
        listed += [f"  {more}" for more in (row.source, row.note) if more]
    out = [f"What YAPP's {where.split('-')[0]} is built with, by whom and under which licence. The texts are below."] + listed
    for ref, number in numbers.items():
        kept = TEXTS / f"{ref}.txt"
        text = tidy((kept if kept.is_file() else ROOT / ref).read_bytes())
        out += ["", "", f"==== Text {number} ====", "", text.strip("\n")]
    return "\n".join(out) + "\n"


def look_at_webrtc(by_hand):
    """LiveKit's build of WebRTC says itself what's in it: the same as by-hand.toml, for here."""
    tag = re.search(r"(?m)^TAG=(\S+)", read_text("scripts/libwebrtc.sh"))[1]
    notices = ROOT / ".libwebrtc" / tag / "LICENSE.md"
    if not notices.is_file():
        return
    system = {"darwin": "macos", "win32": "windows"}.get(sys.platform, "linux")
    named = {
        pathlib.PurePosixPath(path).stem: path
        for entry in by_hand["thing"]
        if f"app-{system}" in entry["where"]
        for path in entry["texts"]
        if "/by-hand/webrtc/" in path
    }
    parts = re.findall(r"(?ms)^# (\S[^\n]*)\n```\n(.*?)\n```\n", tidy(notices.read_bytes()) + "\n")
    if not parts:
        problem(f"{notices.relative_to(ROOT)}: can't read what's in it")
    for part, text in parts:
        file = re.sub(r"[^\w-]", "-", part.replace("+", "p"))
        if file not in named:
            problem(f"WebRTC has {part} in it on {system}, which by-hand.toml doesn't name")
        elif tidy(html.unescape(text)) != read_text(named.pop(file)):
            problem(f"WebRTC's {part}: its licence isn't the text in {HOME}/by-hand/webrtc/{file}.txt any more")
        else:
            continue
        named.pop(file, None)
    for file in sorted(named):
        problem(f"WebRTC has no {file} in it on {system} any more, which by-hand.toml names")


HEAD = """\
# What YAPP is built with. Made by scripts/licences.py from Cargo.lock and by-hand.toml: don't
# change it, run the script again. A text is a file in texts/, or a path in the repository.
#
# {fields}
"""


def put_together():
    by_hand = read_by_hand()
    by_hand["names"] = {(entry["name"], entry.get("version", "")) for entry in by_hand["thing"]}
    old = read_list()
    old_crates = [row for row in old if (row.name, row.version) not in by_hand["names"] and row.name != "Rust's standard library"]
    texts = {}
    crates = crate_rows(by_hand, old_crates, texts)
    rows = crates + rust_row(old, texts) + thing_rows(by_hand, {f"{row.name} {row.version}" for row in crates})
    look_at_files(by_hand, rows)
    look_at_webrtc(by_hand)
    for row in rows:
        for field in row:
            if "|" in field or "\n" in field:
                problem(f"{row.name}: a | or a new line in \"{field}\"")
    rows.sort(key=lambda row: (row.name.lower(), row.name, row.version))
    listed = HEAD.format(fields=" | ".join(FIELDS)) + "".join(" | ".join(row) + "\n" for row in rows)
    listed = re.sub(r" +(?=\|)|(?<=\|) +", " ", listed)
    return rows, listed, texts


def compare(listed, texts):
    """What the repository has, against what it should have."""
    before = read_list()
    after = [Row(*[f.strip() for f in line.split("|")]) for line in listed.split("\n") if line and line[0] != "#"]
    had, has = ({(r.name, r.version): r for r in rows} for rows in (before, after))
    changes = [f"{' '.join(key)}: built in, and not in the list" for key in has if key not in had]
    changes += [f"{' '.join(key)}: in the list, and not built in any more" for key in had if key not in has]
    for key in has:
        if key in had and has[key] != had[key]:
            fields = [f for f, a, b in zip(FIELDS, had[key], has[key]) if a != b]
            changes.append(f"{' '.join(key)}: another {' and '.join(fields)} than in the list")
    there = {path.stem: path for path in TEXTS.glob("*.txt")}
    changes += [f"texts/{name}.txt is missing" for name in texts if name not in there]
    changes += [f"texts/{name}.txt isn't used any more" for name in there if name not in texts]
    changes += [f"texts/{name}.txt was changed" for name in texts if name in there and tidy(there[name].read_bytes()) != texts[name]]
    if not changes and LIST.is_file() and tidy(LIST.read_bytes()) != tidy(listed):
        changes.append("built-in.txt isn't as the script writes it")
    return changes


def main():
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8")
    ask = sys.argv[1:]
    if len(ask) == 2 and ask[0] == "--file":
        sys.stdout.write(beside(ask[1], read_list()))
        return
    if ask not in ([], ["--check"], ["--count"]):
        sys.exit(__doc__)
    rows, listed, texts = put_together()
    if ask == ["--count"]:
        for licence, count in collections.Counter(row.licence for row in rows).most_common():
            print(f"{count:4}  {licence}")
        return
    changes = compare(listed, texts)
    if not ask:
        TEXTS.mkdir(exist_ok=True)
        for path in TEXTS.glob("*.txt"):
            if path.stem not in texts:
                path.unlink()
        for name, text in texts.items():
            (TEXTS / f"{name}.txt").write_bytes(text.encode("utf-8"))
        LIST.write_bytes(listed.encode("utf-8"))
    for remark in remarks:
        print(f"note: {remark}")
    for what in problems:
        print(f"error: {what}", file=sys.stderr)
    if ask and changes:
        for what in changes[:40]:
            print(f"error: {what}", file=sys.stderr)
        if len(changes) > 40:
            print(f"error: and {len(changes) - 40} more", file=sys.stderr)
        print("Run scripts/licences.py and commit what it writes.", file=sys.stderr)
    if problems or (ask and changes):
        sys.exit(1)
    different = len(texts) + len({path for row in rows for path in row.texts.split() if "/" in path})
    print(f"licences: {len(rows)} things built in, {different} texts" + ("" if ask else f", {len(changes)} changes"))


if __name__ == "__main__":
    main()
