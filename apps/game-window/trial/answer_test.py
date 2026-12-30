#!/usr/bin/env python3
"""Offline tests for what the trial makes of a page that asks for the microphone, the camera or the
place: python3 trial/answer_test.py. No window opens; the page's own part runs in Node."""

import contextlib
import io
import json
import pathlib
import subprocess
import time
import unittest

from run import NO, PAGES, Trial

DENIED = {name: no + (" Permission denied" if no.endswith(":") else "") for name, no in NO.items()}


class Window:
    """A window whose page has heard `heard` and that has refused, each after so many seconds."""

    def __init__(self, name, heard=(), refused=None):
        self.name, self.heard, self.refused, self.began = name, heard, refused, time.monotonic()

    @property
    def lines(self):
        there = self.refused is not None and time.monotonic() - self.began >= self.refused
        return [(1000, "pressed 1 true")] + ([(1000 + self.refused * 1000, "refused permission 2")] if there else [])

    def wait(self, start, _):
        return next(((at, line[len(start) + 1:]) for at, line in self.lines if line.startswith(start + " ")), None)

    def value(self, _):
        said = [text for at, text in self.heard if time.monotonic() - self.began >= at]
        return {"results": {f"pressed {self.name}": said[-1]} if said else {}}


class Answers(unittest.TestCase):
    def through(self, name="camera", up=True, **what):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            got, _ = Trial.__new__(Trial).answer(Window(name, **what), name, up, seconds=0.8)
        self.printed = out.getvalue()
        return got

    def test_our_refusal_and_a_page_that_heard_no_are_clean(self):
        for name, no in DENIED.items():
            self.assertIs(self.through(name, heard=[(0, no)], refused=0), False, name)

    def test_a_slow_no_is_waited_for_and_says_how_slow(self):
        for name, no in DENIED.items():
            self.assertIs(self.through(name, heard=[(0, "waiting"), (0.4, no)], refused=0.3), False, name)
            self.assertIn(f"refused the {name} 0.3 s after the press", self.printed)

    # Clean is False and nothing else, so None is as wrong as True.
    def test_without_our_refusal_it_isnt_clean(self):
        for heard in ([(0, DENIED["camera"])], [(0, "waiting")], [(0, "waiting"), (0.2, DENIED["camera"])]):
            self.assertIsNot(self.through(heard=heard), False, heard)

    def test_a_yes_isnt_clean_at_once_or_late(self):
        for heard in ([(0, "tried")], [(0, "waiting"), (0.4, "tried")]):
            self.assertIs(self.through(heard=heard), True, heard)

    def test_a_yes_isnt_clean_although_we_refused(self):
        for heard in ([(0, "tried")], [(0, "waiting"), (0.4, "tried")]):
            self.assertIs(self.through(heard=heard, refused=0.1), True, heard)

    def test_a_page_that_never_hears_isnt_clean(self):
        for heard in ([], [(0, "waiting")]):
            self.assertIsNone(self.through(heard=heard, refused=0.1), heard)

    def test_another_error_isnt_a_no(self):
        for name, error in [("camera", "threw NotFoundError: Requested device not found"), ("camera", "threw TypeError: x"),
                            ("place", "threw Error: code 2"), ("place", "threw Error: code 3")]:
            self.assertIsNone(self.through(name, heard=[(0, error)], refused=0), error)

    def test_without_the_wall_a_question_nobody_answers_got_through(self):
        self.assertIs(self.through(up=False, heard=[(0, "waiting")]), True)
        self.assertIsNot(self.through(up=False, heard=[(0, DENIED["camera"])]), True)
        self.assertIsNot(self.through(up=False, heard=[(0, "waiting")], refused=0), True)


# The page's script with a browser made up around it. Each question is answered as told.
PAGE = """
const vm = require('vm'), fs = require('fs');
const no = Object.assign(new Error('Permission denied'), { name: 'NotAllowedError' });
const pages = { 'at once': [0, true], late: [2000, true], 'no at once': [0, false], 'late no': [2000, false], never: [] };
const open = ([after, yes]) => {
  const page = { setTimeout, URL, Blob, TARGETS: { waits: true }, navigator: { mediaDevices: { getUserMedia: () =>
    new Promise((give, refuse) => { if (after !== undefined) setTimeout(() => yes ? give({}) : refuse(no), after) }) } } };
  page.window = page;
  vm.runInNewContext(fs.readFileSync(process.argv[1], 'utf8'), page);
  page.hostile.press('camera');
  return () => JSON.parse(page.hostile.results()).results['pressed camera'];
};
const said = Object.fromEntries(Object.entries(pages).map(([name, how]) => [name, open(how)]));
const all = () => Object.fromEntries(Object.entries(said).map(([name, get]) => [name, get()]));
setTimeout(() => { const first = all(); setTimeout(() => console.log(JSON.stringify([first, all()])), 1000) }, 1700);
"""


class Page(unittest.TestCase):
    def test_it_writes_down_what_it_hears_after_waiting(self):
        script = pathlib.Path(PAGES / "hostile" / "hostile.js")
        done = subprocess.run(["node", "-e", PAGE, str(script)], capture_output=True, text=True, timeout=60, check=True)
        first, then = json.loads(done.stdout)
        no = "threw NotAllowedError: Permission denied"
        self.assertEqual(first, {"at once": "tried", "late": "waiting", "no at once": no, "late no": "waiting", "never": "waiting"})
        self.assertEqual(then, {"at once": "tried", "late": "tried", "no at once": no, "late no": no, "never": "waiting"})


if __name__ == "__main__":
    unittest.main(verbosity=0)
