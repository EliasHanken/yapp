"""Offline tests for box/games-word.py: GitHub is a table of made-up answers."""

import importlib.util
import json
import pathlib
import tempfile
import threading
import unittest
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer

HERE = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("games_word", HERE / "box" / "games-word.py")
games = importlib.util.module_from_spec(spec)
spec.loader.exec_module(games)

HOUR, DAY = 3600, 86400
NOW = 1_800_000_000


def result(version, at, clean=5, of=5, view="stable", walls=1, run=1, artifact=None):
    return {"artifact": artifact or at, "run": run, "walls": walls, "version": version, "clean": clean, "of": of, "view": view, "at": at}


def twenty(version, last=NOW, **more):
    """Four times five clean ones, over two days."""
    return [result(version, last - day * DAY, **more) for day in (3, 2, 1, 0)]


class Held(unittest.TestCase):
    def held(self, results, **more):
        return games.held(results, NOW, **more)

    def test_twenty_clean_ones_over_two_days_are_enough(self):
        self.assertEqual(self.held(twenty("159.0.1.1")), {"1": [159]})

    def test_fewer_or_all_at_once_are_not(self):
        self.assertEqual(self.held(twenty("159.0.1.1")[1:]), {})
        at_once = [result("159.0.1.1", NOW - n * HOUR) for n in range(8)]
        self.assertEqual(self.held(at_once), {})

    def test_one_that_isnt_clean_starts_them_anew(self):
        after = twenty("159.0.1.1") + [result("159.0.2.1", NOW, clean=4)]
        self.assertEqual(self.held(after), {})
        long_ago = [result("159.0.1.1", NOW - 5 * DAY, clean=4)] + twenty("159.0.1.1")
        self.assertEqual(self.held(long_ago), {"1": [159]})

    def test_one_whose_cause_was_found_counts_for_nothing(self):
        spoilt = twenty("159.0.1.1") + [result("159.0.2.1", NOW, clean=4, run=77)]
        self.assertEqual(self.held(spoilt, explained=[77]), {"1": [159]})

    def test_dev_and_canary_prove_nothing_yet_and_take_nothing(self):
        early = twenty("162.0.1.1", view="canary") + twenty("161.0.1.1", view="dev")
        self.assertEqual(self.held(early), {})
        bad = twenty("160.0.1.1", view="beta") + [result("160.0.0.1", NOW, clean=0, view="dev")]
        self.assertEqual(self.held(bad), {"1": [160]})

    def test_each_walls_have_their_own(self):
        both = twenty("159.0.1.1") + twenty("160.0.1.1", walls=2, view="beta")
        self.assertEqual(self.held(both), {"1": [159], "2": [160]})

    def test_walls_nobody_attacked_for_a_week_hold_nothing(self):
        self.assertEqual(self.held(twenty("159.0.1.1", last=NOW - 8 * DAY)), {})
        # An older version goes on counting while its walls are still attacked every day.
        older = twenty("158.0.1.1", last=NOW - 8 * DAY) + [result("159.0.1.1", NOW)]
        self.assertEqual(self.held(older), {"1": [158]})


class Names(unittest.TestCase):
    def test_a_result_is_read_from_its_name(self):
        name = "held_walls-1_159.0.4402.78_5-of-5_stable_windows-latest_try-1"
        read = games.read_name(name)
        self.assertEqual(read, {"walls": 1, "version": "159.0.4402.78", "clean": 5, "of": 5, "view": "stable", "place": "windows-latest"})

    def test_anything_else_is_none(self):
        good = "held_walls-1_159.0.4402.78_5-of-5_stable_windows-latest_try-1"
        for odd in ["", "game-inside-trial", good + "x\n", good.replace("5-of-5", "6-of-5"), good.replace("5-of-5", "0-of-0"),
                    good.replace("stable", "mine"), good.replace("159.0.4402.78", "159"), good.replace("5-of-5", "99-of-99")]:
            self.assertIsNone(games.read_name(odd), odd)


JOBS = ["image on windows-latest", "stable on windows-latest", "beta on windows-latest", "dev on windows-latest",
        "canary on windows-latest", "image on windows-2022", "stable on windows-2022"]


def names(version="159.0.4402.78", bad=(), attempt=1, walls=1):
    """What a run with nothing missing leaves; the jobs in `bad` weren't clean."""
    found = []
    for job in JOBS:
        view, place = job.split(" on ")
        clean = 4 if job in bad else 5
        if job == "image on windows-2022":
            found.append(f"held_walls-{walls}_131.0.2903.86_{clean}-of-5_refused_{place}_try-{attempt}")
        else:
            found.append(f"held_walls-{walls}_{version}_{clean}-of-5_{view}_{place}_try-{attempt}")
    return found


def when(at):
    return datetime.fromtimestamp(at, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


class Hub:
    """What GitHub answers, and what it was asked."""

    def __init__(self):
        self.runs, self.artifacts, self.jobs, self.asked, self.down = [], {}, {}, [], False

    def add(self, run, left, attempt=1, at=NOW, jobs=JOBS, **other):
        self.runs = [r for r in self.runs if r["id"] != run]
        ours = {"id": games.REPOSITORY}
        self.runs.append({"id": run, "run_number": run, "event": "schedule", "head_branch": "main", "status": "completed",
                          "run_attempt": attempt, "path": ".github/workflows/game-window-views.yml", "updated_at": when(at),
                          "repository": ours, "head_repository": ours, **other})
        self.runs.sort(key=lambda r: -r["run_number"])
        kept = self.artifacts.setdefault(run, [])
        first = run * 1000 + len(self.asked) * 100
        kept += [{"id": first + n, "name": name, "created_at": when(at)} for n, name in enumerate(left)]
        self.jobs.setdefault(run, []).extend({"name": job, "started_at": when(at - 600 + attempt)} for job in jobs)

    def two_days(self, first=1):
        """Clean ones, twice a day, until now."""
        for n in range(5):
            self.add(first + n, names(), at=NOW - (4 - n) * 12 * HOUR)

    def __call__(self, path):
        self.asked.append(path)
        if self.down:
            raise OSError("no network")
        if "/runs/" in path:
            run = int(path.split("/runs/")[1].split("/")[0])
            what = "artifacts" if "/artifacts" in path else "jobs"
            found = getattr(self, what)[run]
            if what == "jobs" and "?filter=all&" not in path:
                latest = max(job["started_at"] for job in found)
                found = [job for job in found if job["started_at"] == latest]
            return {"total_count": len(found), what: found}
        return {"total_count": len(self.runs), "workflow_runs": self.runs}


class Whole(unittest.TestCase):
    def setUp(self):
        kept = tempfile.TemporaryDirectory()
        self.addCleanup(kept.cleanup)
        folder = pathlib.Path(kept.name)
        (folder / "one" / "games").mkdir(parents=True)
        self.places = games.Places(state=folder / "results.json", by_hand=folder / "by-hand.json",
                                   out=[folder / "one" / "games", folder / "two" / "games"])
        self.hub = Hub()

    def word(self, place=0):
        return json.loads((self.places.out[place] / "word.json").read_text())

    def turn(self, now=NOW):
        games.turn(self.places, self.hub, now)
        return self.word()["windows"]

    def results(self):
        return json.loads(self.places.state.read_text())["results"]

    def test_two_days_of_clean_runs_hold(self):
        self.hub.two_days()
        self.assertEqual(self.turn(), {"1": [159]})

    def test_what_is_seen_once_is_kept_and_not_asked_for_again(self):
        self.hub.add(1, [*names(), "something-else"])
        self.turn()
        self.turn()
        self.assertEqual(sum("/artifacts" in path for path in self.hub.asked), 1)
        self.assertEqual(len(self.results()), len(JOBS))

    def test_a_run_tried_again_hides_nothing(self):
        self.hub.two_days()
        self.hub.add(6, names(bad=["stable on windows-latest"]))
        self.assertEqual(self.turn(), {})
        # Only that job again, and its first result is gone from GitHub by then.
        self.hub.artifacts[6] = [a for a in self.hub.artifacts[6] if "4-of-5" not in a["name"]]
        again = [name for name in names(attempt=2) if "_stable_windows-latest" in name]
        self.hub.add(6, again, attempt=2, jobs=["stable on windows-latest"])
        self.assertEqual(self.turn(), {})

    def test_a_result_that_is_missing_isnt_clean(self):
        for job in ("image on windows-latest", "stable on windows-2022", "beta on windows-latest"):
            with self.subTest(job):
                self.setUp()
                self.hub.two_days()
                left = [name for name, its in zip(names(), JOBS) if its != job]
                self.hub.add(6, left)
                self.assertEqual(self.turn(), {})
                games.by_hand(self.places, "explained", "6")
                self.assertEqual(self.turn(), {"1": [159]})

    def test_a_result_taken_away_before_the_job_ran_again_is_missing(self):
        self.hub.two_days()
        self.hub.add(6, [name for name in names() if "_stable_windows-latest" not in name])
        again = [name for name in names(attempt=2) if "_stable_windows-latest" in name]
        self.hub.add(6, again, attempt=2, jobs=["stable on windows-latest"])
        self.assertEqual(self.turn(), {})

    def test_a_run_that_attacked_nothing_isnt_clean(self):
        self.hub.two_days()
        self.hub.add(6, [], jobs=["What to attack"])
        self.assertEqual(self.turn(), {})

    def test_early_warnings_may_be_missing(self):
        self.hub.two_days()
        self.hub.add(6, [name for name in names() if "_canary_" not in name and "_dev_" not in name])
        self.assertEqual(self.turn(), {"1": [159]})

    def test_a_release_with_other_walls_needs_its_own_results(self):
        theirs = [f"{job} (desktop-v0.0.9)" for job in JOBS]
        for n in range(5):
            self.hub.add(1 + n, names(walls=2) + names(), at=NOW - (4 - n) * 12 * HOUR, jobs=JOBS + theirs)
        self.assertEqual(self.turn(), {"1": [159], "2": [159]})
        self.hub.add(6, names(walls=2), jobs=JOBS + theirs)
        self.assertEqual(self.turn(), {})

    def test_a_run_that_is_gone_isnt_clean(self):
        self.hub.two_days()
        self.hub.add(7, names())
        # GitHub's list can lag, so once isn't enough.
        self.assertEqual(self.turn(), {"1": [159]})
        self.assertEqual(self.turn(), {})
        games.by_hand(self.places, "explained", "6")
        self.assertEqual(self.turn(), {"1": [159]})

    def test_only_runs_by_the_clock_on_main_count(self):
        others = {"id": 7}
        for run, other in enumerate([{"event": "pull_request"}, {"event": "workflow_dispatch"}, {"head_branch": "mine"},
                                     {"repository": others}, {"head_repository": others}, {"path": ".github/workflows/x.yml"}]):
            self.hub.add(run + 1, names(), **other)
        self.turn()
        self.assertEqual(self.results(), [])

    def test_after_losing_its_results_it_says_nothing_until_it_has_read_them_all(self):
        for n in range(30):
            self.hub.add(1 + n, names(), at=NOW - (29 - n) * 12 * HOUR)
        self.places.state.write_text("{")
        self.assertEqual(self.turn(), {})
        self.assertEqual(self.turn(), {"1": [159]})

    def test_off_by_hand_wins_and_needs_no_network(self):
        self.hub.two_days()
        self.assertEqual(self.turn(), {"1": [159]})
        self.hub.down = True
        games.by_hand(self.places, "off", "windows")
        self.turn(NOW + 1)
        self.assertEqual(self.word(), {"v": 1, "made": NOW + 1, "off": ["windows"], "windows": {}})
        games.by_hand(self.places, "auto", "windows")
        self.assertEqual(self.turn(NOW + 2), {"1": [159]})

    def test_off_is_out_before_github_is_asked(self):
        games.by_hand(self.places, "off", "windows")
        seen = []

        def slow(path):
            seen.append(self.word()["off"])
            raise OSError("no network")

        games.turn(self.places, slow, NOW)
        self.assertEqual(seen, [["windows"]])

    def test_every_address_has_to_say_it(self):
        self.turn()
        self.assertEqual(games.not_said(self.places, "off", "windows", NOW), [self.places.out[0]])
        games.by_hand(self.places, "off", "windows")
        self.turn()
        self.assertEqual(games.not_said(self.places, "off", "windows", NOW), [])
        self.assertEqual(games.not_said(self.places, "off", "windows", NOW + 1), [self.places.out[0]], "an old word")
        # Another address came since: without a folder it says nothing.
        self.places.out[1].parent.mkdir()
        self.turn()
        self.assertEqual(games.not_said(self.places, "off", "windows", NOW), [self.places.out[1]])
        self.places.out[1].mkdir()
        self.turn()
        self.assertEqual(games.not_said(self.places, "off", "windows", NOW), [])
        self.assertEqual(self.word(1)["off"], ["windows"])
        self.assertEqual(games.not_said(self.places, "auto", "windows", NOW), self.places.out)

    def test_what_cant_be_read_by_hand_turns_everything_off(self):
        self.hub.two_days()
        self.turn()
        for odd in ["{", "[]", '{"off": "windows"}', '{"off": ["windows", 3]}']:
            self.places.by_hand.write_text(odd)
            self.turn()
            self.assertEqual(self.word(), {"v": 1, "made": NOW, "off": ["macos", "windows"], "windows": {}}, odd)


class Asking(unittest.TestCase):
    def test_nobody_is_followed_elsewhere(self):
        class Elsewhere(BaseHTTPRequestHandler):
            asked = []

            def do_GET(self):
                self.asked.append(self.path)
                self.send_response(302)
                self.send_header("Location", "/elsewhere")
                self.end_headers()

            def log_message(self, *_):
                pass

        host = HTTPServer(("127.0.0.1", 0), Elsewhere)
        self.addCleanup(host.server_close)
        threading.Thread(target=host.serve_forever, daemon=True).start()
        self.addCleanup(host.shutdown)
        with self.assertRaises(OSError):
            games.github("/runs", f"http://127.0.0.1:{host.server_port}")
        self.assertEqual(Elsewhere.asked, ["/runs"])


if __name__ == "__main__":
    unittest.main(verbosity=0)
