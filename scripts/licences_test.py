#!/usr/bin/env python3
"""The tests of scripts/licences.py: `python3 scripts/licences_test.py`."""

import pathlib
import tempfile
import unittest
from unittest import mock

import licences

MIT = """Copyright (c) 2020 Somebody

Permission is hereby granted, free of charge, to any person obtaining a copy of this software,
to permit persons to whom the Software is furnished to do so, subject to the following:
The above copyright notice and this permission notice shall be included in all copies.
"""
LGPL = "GNU LESSER GENERAL PUBLIC LICENSE\nVersion 2.1, February 1999\nTERMS AND CONDITIONS FOR COPYING"


class Texts(unittest.TestCase):
    def test_a_text_is_the_same_whatever_the_line_ends(self):
        self.assertEqual(licences.tidy(b"\xef\xbb\xbfa  \r\nb\r\n\r\n"), licences.tidy(b"\na\nb"))

    def test_a_text_is_known_by_what_it_says(self):
        self.assertEqual(licences.licences_in(MIT), {"MIT"})
        self.assertEqual(licences.licences_in(MIT.replace("\n", "\n// ")), {"MIT"})
        self.assertEqual(licences.licences_in("MIT OR Apache-2.0"), set())
        self.assertEqual(licences.licences_in("Under the Apache License, Version 2.0: see the web"), set())

    def test_the_repositorys_own_texts_are_known(self):
        for name in ("MIT", "Apache-2.0", "CC-BY-4.0", "AGPL-3.0-only"):
            self.assertIn(name, licences.licences_in(licences.read_text(f"LICENSES/{name}.txt")))

    def test_a_choice_needs_one_and_a_sum_needs_all(self):
        for expression, found, enough in [
            ("MIT OR Apache-2.0", {"MIT"}, True),
            ("MIT/Apache-2.0", {"Apache-2.0"}, True),
            ("MIT AND BSD-3-Clause", {"MIT"}, False),
            ("(MIT OR Apache-2.0) AND Unicode-3.0", {"MIT"}, False),
            ("(MIT OR Apache-2.0) AND Unicode-3.0", {"MIT", "Unicode-3.0"}, True),
            ("Apache-2.0 WITH LLVM-exception", {"Apache-2.0"}, False),
            ("Apache-2.0 WITH LLVM-exception OR MIT", {"MIT"}, True),
            ("MIT", set(), False),
            ("LGPL-2.1-only", {"LGPL-2.1-or-later"}, True),
            ("", {"MIT"}, False),
        ]:
            self.assertEqual(licences.covered(expression, found), enough, expression)


class BesideAProgram(unittest.TestCase):
    """The file that goes along with a program that can't show them itself."""

    def setUp(self):
        licences.problems.clear()
        self.addCleanup(licences.problems.clear)

    def test_it_has_what_is_in_that_program_and_each_text_once(self):
        mit, apache = "LICENSES/MIT.txt", "LICENSES/Apache-2.0.txt"
        empty = licences.Row(*[""] * len(licences.FIELDS))
        rows = [
            empty._replace(name="one", version="1.0", by="Ada", licence="MIT OR Apache-2.0", source="https://one.example",
                           where="app-linux server-linux", texts=f"{mit} {apache}"),
            empty._replace(name="two", licence="MIT", where="server-linux", note="Changed by us.", texts=mit),
            empty._replace(name="three", licence="MIT", where="app-linux server-linux-else", texts=mit),
        ]
        file = licences.beside("server-linux", rows)
        self.assertIn("one 1.0\n  by Ada\n  MIT OR Apache-2.0: texts 1, 2\n  https://one.example\n", file)
        self.assertIn("two\n  MIT: text 1\n  Changed by us.\n", file)
        self.assertNotIn("three", file)
        for path in (mit, apache):
            self.assertEqual(file.count(licences.tidy(licences.read_text(path).encode()).strip()), 1)

    def test_the_servers_and_the_agents_have_all_of_theirs(self):
        rows = licences.read_list()
        for where in ("server-linux", "agent-linux", "agent-macos", "agent-windows"):
            file = licences.beside(where, rows)
            inside = [row for row in rows if where in row.where.split()]
            self.assertGreater(len(inside), 100)
            for row in inside:
                self.assertIn(f"\n{row.name} {row.version}".rstrip() + "\n", file)

    def test_only_for_a_program_we_have(self):
        for where in ("server-macos", "server", "app-linux", ""):
            with self.assertRaises(SystemExit):
                licences.beside(where, licences.read_list())

    def test_a_release_without_the_file_is_told(self):
        build = "run: cargo build --release --locked -p yapp-server\n"
        written = 'scripts/licences.py --file server-linux > "$stage/LICENCES.txt"\n'
        licences.look_at_release("a.yml", build + "# " + written)
        self.assertIn("a.yml releases the server without its licences", licences.problems[0])
        licences.problems.clear()
        licences.look_at_release("a.yml", build + written)
        licences.look_at_release("b.yml", "cargo build -p yapp-desktop -p yapp-term\n")
        self.assertEqual(licences.problems, [])
        licences.look_at_release("c.yml", "cargo build -p yapp-else\n")
        self.assertIn("yapp-else is released, and isn't in PROGRAMS", licences.problems[0])


class Crates(unittest.TestCase):
    """One made-up crate, `tiny`, in a folder of its own."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = pathlib.Path(folder.name) / "third_party/tiny"
        self.folder.mkdir(parents=True)
        (self.folder / "Cargo.toml").write_text('authors = ["Ada <ada@example.org>"]\n', encoding="utf-8")
        licences.problems.clear()
        licences.remarks.clear()

    def rows(self, licence="MIT", entry=None, unknown=None, old=()):
        asked = ({("tiny", "1.0.0", str(self.folder), licence, ""): {"app-linux"}}, unknown or set())
        self.texts = {}
        with mock.patch.object(licences, "ask_cargo", return_value=asked):
            return licences.crate_rows({"crate": [entry] if entry else []}, old, self.texts)

    def test_a_crate_with_its_text_is_listed(self):
        (self.folder / "LICENSE-MIT").write_text(MIT, encoding="utf-8")
        (row,) = self.rows()
        self.assertEqual(licences.problems, [])
        self.assertEqual((row.name, row.by, row.where), ("tiny", "Ada", "app-linux"))
        self.assertEqual(self.texts[row.texts], licences.tidy(MIT))

    def test_a_crate_without_a_text_is_told(self):
        self.rows()
        self.assertIn("tiny 1.0.0: built in without a licence text", licences.problems[0])

    def test_a_line_that_only_names_the_licence_is_no_text(self):
        (self.folder / "LICENSE").write_text("MIT OR Apache-2.0", encoding="utf-8")
        self.rows("MIT OR Apache-2.0")
        self.assertIn("built in without a licence text", licences.problems[0])

    def test_a_text_by_hand_helps_until_the_crate_brings_one(self):
        entry = {"names": ["tiny"], "texts": ["LICENSES/MIT.txt"]}
        self.rows(entry=entry)
        self.assertEqual(licences.problems, [])
        (self.folder / "LICENSE").write_text(MIT, encoding="utf-8")
        self.rows(entry=entry)
        self.assertIn("brings its licence itself now", licences.problems[0])

    def test_a_stricter_licence_in_a_folder_is_told(self):
        (self.folder / "LICENSE").write_text(MIT, encoding="utf-8")
        (self.folder / "inside").mkdir()
        (self.folder / "inside/COPYING.LIB").write_text(LGPL, encoding="utf-8")
        self.rows()
        self.assertIn("has the text of LGPL-2.1-or-later in it", licences.problems[0])

    def test_what_cant_be_looked_at_keeps_its_line(self):
        (self.folder / "LICENSE").write_text(MIT, encoding="utf-8")
        # Any two crates in Cargo.lock will do, and one that isn't.
        other = licences.Row("libc", self.locked("libc"), "", "MIT", "app-macos", "", "", "", "0" * 16)
        gone = other._replace(name="no-such-crate")
        rows = self.rows(unknown={"app-macos"}, old=[other, gone])
        self.assertEqual([row.name for row in rows], ["tiny", "libc"])
        self.assertIn("app-macos", licences.remarks[0])

    def locked(self, name):
        return licences.re.search(rf'name = "{name}"\nversion = "(.*)"', licences.read_text("Cargo.lock"))[1]


class Things(unittest.TestCase):
    """What by-hand.toml names that isn't a crate."""

    def rows(self, **more):
        licences.problems.clear()
        entry = {
            "name": "LibTiny",
            "by": "Ada",
            "licence": "LGPL-2.1-only",
            "where": ["app-linux"],
            "source": "https://example.org",
            "texts": ["crates/licences/by-hand/libfuse-LGPL-2.1.txt"],
        }
        return licences.thing_rows({"thing": [{**entry, **more}]}, set())

    def test_a_library_people_may_change_says_how(self):
        self.rows()
        self.assertIn("say how in steps", licences.problems[0])
        (row,) = self.rows(steps=["Get it: https://example.org", "Build it."])
        self.assertEqual(licences.problems, [])
        self.assertEqual(row.steps, "Get it: https://example.org ¶ Build it.")

    def test_a_part_goes_by_the_version_of_what_its_in(self):
        steps = ["Build it."]
        self.rows(steps=steps, version="8.0", version_in="scripts/libwebrtc.sh", part_of="TAG=webrtc-")
        self.assertEqual(licences.problems, [])
        self.rows(steps=steps, version="8.0", version_in="scripts/libwebrtc.sh", part_of="TAG=another-")
        self.assertIn("doesn't name TAG=another- any more", licences.problems[0])


if __name__ == "__main__":
    unittest.main()
