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


def result(version, at, clean=5, of=5, view="stable", walls=1, run=None, artifact=None):
    return {"artifact": artifact or at, "run": run or at, "walls": walls, "version": version, "clean": clean, "of": of, "view": view, "at": at}


def twenty(version, last=NOW, **more):
    """Four times five clean ones, over two days."""
    return [result(version, last - day * DAY, **more) for day in (3, 2, 1, 0)]


class Held(unittest.TestCase):
    def held(self, results, **more):
        return games.held(results, NOW, **more)

    def test_twenty_clean_ones_are_enough_however_soon(self):
        self.assertEqual(self.held(twenty("159.0.1.1")), {"1": [159]})
        within_hours = [result("159.0.1.1", NOW - n * 2 * HOUR, clean=10, of=10) for n in range(2)]
        self.assertEqual(self.held(within_hours), {"1": [159]})

    def test_fewer_or_all_from_one_run_are_not(self):
        self.assertEqual(self.held(twenty("159.0.1.1")[1:]), {})
        one_run = [result("159.0.1.1", NOW - n, clean=10, of=10, run=5) for n in range(4)]
        self.assertEqual(self.held(one_run), {})

    def test_after_one_that_isnt_clean_it_takes_two_days(self):
        def since(hours, version="159.0.1.1", **more):
            tries = [result("159.0.1.1", NOW - hours * HOUR, clean=9, of=10)]
            return self.held(tries + [result(version, NOW - n * HOUR, clean=10, of=10, **more) for n in range(6)])

        self.assertEqual(since(7), {}, "sixty clean ones right after")
        self.assertEqual(since(47), {})
        self.assertEqual(since(48), {"1": [159]})
        self.assertEqual(since(7, "160.0.1.1", view="beta"), {"1": [160]}, "each web view by itself")
        self.assertEqual(since(7, walls=2), {"2": [159]}, "and each walls")

    def test_time_alone_heals_nothing(self):
        # The two days are up, and nobody attacked since the first hours.
        tries = [result("159.0.1.1", NOW - 3 * DAY, clean=9, of=10)]
        tries += [result("159.0.1.1", NOW - 3 * DAY + n * HOUR, clean=10, of=10) for n in (1, 2, 3)]
        self.assertEqual(self.held(tries), {})
        self.assertEqual(self.held([*tries, result("159.0.1.1", NOW)]), {"1": [159]})

    def test_after_one_that_is_missing_all_take_two_days(self):
        def since(hours):
            gap = {"run": 3, "at": NOW - hours * HOUR, "missing": "the whole run is gone"}
            # Also a web view that nobody had seen before it.
            return self.held([gap] + [result("160.0.1.1", NOW - n * HOUR, view="beta") for n in range(6)])

        self.assertEqual(since(7), {})
        self.assertEqual(since(48), {"1": [160]})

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
        # What main's newest commit was, and since when.
        self.main = [(0, "first")]

    def add(self, run, left, attempt=1, at=NOW, jobs=JOBS, **other):
        self.runs = [r for r in self.runs if r["id"] != run]
        ours = {"id": games.REPOSITORY}
        self.runs.append({"id": run, "run_number": run, "event": "schedule", "head_branch": "main", "status": "completed",
                          "head_sha": self.newest(when(at - HOUR)),
                          "run_attempt": attempt, "path": ".github/workflows/game-window-views.yml", "updated_at": when(at), "created_at": when(at - HOUR),
                          "run_started_at": when(at - HOUR),
                          "repository": ours, "head_repository": ours, **other})
        self.runs.sort(key=lambda r: -r["run_number"])
        kept = self.artifacts.setdefault(run, [])
        first = run * 1000 + len(self.asked) * 100
        kept += [{"id": first + n, "name": name, "created_at": when(at)} for n, name in enumerate(left)]
        self.jobs.setdefault(run, []).extend({"name": job, "started_at": when(at - 600 + attempt)} for job in jobs)

    def newest(self, until):
        return [commit for since, commit in self.main if when(since) <= until][-1]

    def by_hand(self, run, left=None, at=NOW, **other):
        """One started by hand, with ten attacks for each."""
        left = [name.replace("5-of-5", "10-of-10") for name in names()] if left is None else left
        self.add(run, left, at=at, **{"event": "workflow_dispatch", **other})

    def two_days(self, first=1):
        """Clean ones, twice a day, until now."""
        for n in range(5):
            self.add(first + n, names(), at=NOW - (4 - n) * 12 * HOUR)

    def __call__(self, path):
        self.asked.append(path)
        if self.down:
            raise OSError("no network")
        if path.startswith("/commits?sha=refs/heads/main&"):
            return [{"sha": self.newest(path.split("&until=")[1].split("&")[0])}]
        if "/runs/" in path:
            run = int(path.split("/runs/")[1].split("/")[0])
            what = "artifacts" if "/artifacts" in path else "jobs"
            found = getattr(self, what)[run]
            if what == "jobs" and "?filter=all&" not in path:
                latest = max(job["started_at"] for job in found)
                found = [job for job in found if job["started_at"] == latest]
            return {"total_count": len(found), what: found}
        page = int(path.partition("&page=")[2] or 1)
        return {"total_count": len(self.runs), "workflow_runs": self.runs[(page - 1) * 100:page * 100]}

    def others(self, first, many):
        """That many runs of pull requests."""
        for run in range(first, first + many):
            self.add(run, [], event="pull_request", head_branch="mine", jobs=[])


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

    def test_other_kinds_of_runs_say_nothing(self):
        self.hub.two_days()
        self.hub.add(6, names(bad=JOBS), event="pull_request", head_branch="mine")
        self.hub.add(7, names(bad=JOBS), event="workflow_dispatch", head_branch="mine")
        self.assertEqual(self.turn(), {"1": [159]})
        for run in range(8, 12):
            self.hub.add(run, names("160.0.1.1"), event="workflow_dispatch", head_branch="mine", at=NOW - (12 - run) * DAY)
        self.assertEqual(self.turn(), {"1": [159]})

    def test_two_started_by_hand_are_enough(self):
        self.hub.by_hand(1, at=NOW - 2 * HOUR)
        self.assertEqual(self.turn(), {})
        self.hub.by_hand(2)
        self.assertEqual(self.turn(), {"1": [159]})

    def test_one_by_hand_and_one_by_the_clock_count_together(self):
        self.hub.by_hand(1, at=NOW - 2 * HOUR)
        self.hub.add(2, names())
        # On two Windows versions, so ten of it by the clock.
        self.assertEqual(self.turn(), {"1": [159]})

    def test_one_run_started_again_is_still_one(self):
        self.hub.by_hand(1, at=NOW - 2 * HOUR)
        self.hub.by_hand(1, names(attempt=2), attempt=2)
        self.assertEqual(self.turn(), {})

    def test_nobody_starts_runs_until_one_fits(self):
        bad = names(bad=["stable on windows-latest"])
        ways = {"it failed": {"left": bad}, "it was cancelled": {"left": [], "jobs": [], "conclusion": "cancelled"},
                "a result was taken away": {"left": [name for name in names() if "_stable_windows-latest" not in name]}}
        for way, how in ways.items():
            with self.subTest(way):
                self.setUp()
                self.hub.two_days()
                self.assertEqual(self.turn(), {"1": [159]})
                self.hub.by_hand(6, **how)
                self.assertEqual(self.turn(), {})
                for run in range(7, 12):
                    self.hub.by_hand(run, at=NOW + (run - 6) * HOUR)
                self.assertEqual(self.turn(NOW + 6 * HOUR), {}, "a hundred clean ones right after")
                self.hub.by_hand(12, at=NOW + 2 * DAY)
                self.assertEqual(self.turn(NOW + 2 * DAY), {"1": [159]})

    def test_one_by_hand_that_is_gone_or_never_ends_isnt_clean(self):
        self.hub.two_days()
        self.hub.by_hand(6, [], status="in_progress")
        self.assertEqual(self.turn(), {"1": [159]})
        self.assertEqual(self.turn(NOW + 12 * HOUR), {})
        self.setUp()
        self.hub.two_days()
        self.hub.by_hand(6, names(bad=JOBS), status="in_progress")
        self.turn()
        self.hub.runs = [run for run in self.hub.runs if run["id"] != 6]
        self.hub.by_hand(7)
        self.turn()
        self.assertEqual(self.turn(), {})

    def clean_until(self, hours):
        """Run 1 is there already; clean ones by hand every six hours after it."""
        for n in range(1, hours // 6 + 1):
            self.hub.by_hand(1 + n, at=NOW + n * 6 * HOUR)

    def test_a_result_lost_again_takes_two_days_again(self):
        lost = [name for name in names() if "_stable_windows-latest" not in name]
        self.hub.by_hand(1, lost)
        self.clean_until(48)
        self.assertEqual(self.turn(NOW + 50 * HOUR), {"1": [159]})
        self.hub.by_hand(1, lost, attempt=2, at=NOW + 51 * HOUR)
        self.assertEqual(self.turn(NOW + 52 * HOUR), {})
        self.assertEqual([one["at"] for one in self.results() if games.is_gap(one)], [NOW + 51 * HOUR])

    def test_one_that_never_ended_and_then_breaks_off_takes_two_days_again(self):
        self.hub.by_hand(1, [], jobs=[], status="in_progress")
        self.assertEqual(self.turn(NOW + 12 * HOUR), {})
        self.clean_until(72)
        self.assertEqual(self.turn(NOW + 72 * HOUR), {"1": [159]}, "once is enough while it goes on")
        self.hub.by_hand(1, [], jobs=[], at=NOW + 73 * HOUR, conclusion="cancelled")
        self.assertEqual(self.turn(NOW + 74 * HOUR), {})

    def test_one_started_again_that_never_ends_isnt_clean(self):
        self.hub.two_days()
        self.assertEqual(self.turn(), {"1": [159]})
        again = {"attempt": 2, "status": "in_progress", "created_at": when(NOW - 49 * HOUR)}
        self.hub.add(1, [], at=NOW + 2 * HOUR, jobs=[], **again)
        # From when it was started again, not from when it first was.
        self.assertEqual(self.turn(NOW + 2 * HOUR), {"1": [159]})
        self.assertEqual(self.turn(NOW + 13 * HOUR), {"1": [159]})
        self.assertEqual(self.turn(NOW + 14 * HOUR), {})

    def test_one_started_again_and_then_deleted_isnt_clean(self):
        self.hub.two_days()
        self.assertEqual(self.turn(), {"1": [159]})
        self.hub.add(2, [], attempt=2, status="in_progress", jobs=[])
        self.assertEqual(self.turn(), {"1": [159]})
        self.hub.runs = [run for run in self.hub.runs if run["id"] != 2]
        self.turn()
        self.assertEqual(self.turn(), {})

    def test_an_old_one_started_again_and_then_deleted_went_just_now(self):
        for n in range(9):
            self.hub.add(1 + n, names(), at=NOW - (8 - n) * 12 * HOUR)
        self.turn()
        self.assertEqual(self.turn(), {"1": [159]})
        self.hub.add(2, [], attempt=2, status="in_progress", jobs=[])
        self.assertEqual(self.turn(NOW + HOUR), {"1": [159]})
        self.hub.runs = [run for run in self.hub.runs if run["id"] != 2]
        self.turn(NOW + 2 * HOUR)
        self.assertEqual(self.turn(NOW + 3 * HOUR), {})
        self.assertEqual([one["at"] for one in self.results() if games.is_gap(one)], [NOW + 3 * HOUR])

    def test_one_that_never_ended_and_is_deleted_went_just_now(self):
        self.hub.by_hand(1, [], jobs=[], status="in_progress")
        self.assertEqual(self.turn(NOW + 12 * HOUR), {})
        self.clean_until(78)
        self.turn(NOW + 78 * HOUR)
        self.assertEqual(self.turn(NOW + 79 * HOUR), {"1": [159]})
        self.hub.runs = [run for run in self.hub.runs if run["id"] != 1]
        self.turn(NOW + 80 * HOUR)
        self.assertEqual(self.turn(NOW + 81 * HOUR), {})

    def test_one_by_hand_that_isnt_what_main_was_is_no_evidence(self):
        # A tag named "main" looks like the branch, with any workflow in it or an old attack.
        self.hub.main = [(0, "old"), (NOW - 5 * DAY, "new")]
        for commit in ("never on main", "old"):
            with self.subTest(commit):
                self.hub.runs.clear()
                self.places.state.unlink(missing_ok=True)
                self.hub.by_hand(1, at=NOW - 2 * HOUR, head_sha=commit)
                self.hub.by_hand(2, head_sha=commit)
                self.assertEqual(self.turn(), {})
                self.hub.by_hand(2, [], attempt=2, head_sha=commit)
                self.assertEqual(self.turn(), {})
                self.assertEqual([one for one in self.results() if not games.is_gap(one)], [])

    def test_what_main_was_is_asked_of_the_branch_and_of_then(self):
        self.hub.main = [(0, "old"), (NOW - 90 * 60, "new")]
        self.hub.by_hand(1, at=NOW - 2 * HOUR)
        self.hub.by_hand(2)
        self.assertEqual([run["head_sha"] for run in self.hub.runs], ["new", "old"])
        self.assertEqual(self.turn(), {"1": [159]})
        self.assertIn(f"/commits?sha=refs/heads/main&until={when(NOW - HOUR)}&per_page=1", self.hub.asked)

    def test_one_by_hand_from_another_repository_is_no_evidence(self):
        for other in [{"repository": {"id": 7}}, {"head_repository": {"id": 7}}, {"path": ".github/workflows/x.yml"}]:
            with self.subTest(other):
                self.setUp()
                self.hub.by_hand(1, at=NOW - 2 * HOUR, **other)
                self.hub.by_hand(2, **other)
                self.assertEqual(self.turn(), {})

    def test_one_by_hand_from_before_they_counted_is_read_too(self):
        self.hub.by_hand(1, at=NOW - 2 * HOUR)
        self.hub.by_hand(2)
        games.write(self.places.state, {"upto": 2, "open": {}, "again": {}, "results": [], "behind": False})
        self.assertEqual(self.turn(), {"1": [159]})

    def test_a_scheduled_run_that_isnt_ours_is_no_evidence(self):
        others = {"id": 7}
        for other in [{"head_branch": "mine"}, {"repository": others}, {"head_repository": others}, {"path": ".github/workflows/x.yml"}]:
            with self.subTest(other):
                self.setUp()
                for n in range(5):
                    self.hub.add(1 + n, names(), at=NOW - (4 - n) * 12 * HOUR, **other)
                self.assertEqual(self.turn(), {})

    def test_one_behind_many_others_is_found(self):
        for many in (99, 100, 101, 250):
            with self.subTest(many):
                self.setUp()
                self.hub.two_days()
                self.assertEqual(self.turn(), {"1": [159]})
                self.hub.add(6, names(bad=["stable on windows-latest"]))
                self.hub.others(7, many)
                self.assertEqual(self.turn(), {})
                self.hub.add(7 + many, names())
                self.assertEqual(self.turn(), {})

    def test_one_that_is_gone_behind_many_others_is_missed(self):
        self.hub.two_days()
        self.turn()
        self.hub.others(7, 130)
        self.turn()
        self.assertEqual(self.turn(), {})

    def test_the_newest_that_is_gone_is_missed_with_the_next(self):
        self.hub.two_days()
        self.hub.add(6, [], status="in_progress")
        self.assertEqual(self.turn(), {"1": [159]})
        self.hub.runs = [run for run in self.hub.runs if run["id"] != 6]
        self.turn()
        self.assertEqual(self.turn(), {}, "seen while it ran")

    def test_numbers_that_begin_again_hide_nothing(self):
        self.hub.two_days()
        self.assertEqual(self.turn(), {"1": [159]})
        self.hub.runs.clear()
        self.hub.add(101, names(bad=["stable on windows-latest"]), run_number=1)
        self.assertEqual(self.turn(), {})

    def test_more_than_can_be_read_says_nothing(self):
        self.hub.two_days()
        self.assertEqual(self.turn(), {"1": [159]})
        self.hub.others(6, 100 * games.PAGES + 50)
        self.assertEqual(self.turn(), {})

    def test_one_that_runs_is_waited_for_and_not_for_ever(self):
        self.hub.two_days()
        self.hub.add(6, [], status="in_progress")
        self.hub.add(7, names())
        self.assertEqual(self.turn(), {"1": [159]})
        self.assertEqual(self.turn(NOW + 12 * HOUR), {})

    def test_one_that_ran_is_read_when_it_ended(self):
        self.hub.two_days()
        self.hub.add(6, [], status="queued", jobs=[])
        self.hub.others(7, 120)
        self.assertEqual(self.turn(), {"1": [159]})
        self.hub.add(6, names(bad=["beta on windows-latest"]))
        self.assertEqual(self.turn(), {})

    def test_one_that_was_broken_off_isnt_clean(self):
        for left, jobs in [([], []), ([], JOBS), (names(bad=JOBS), JOBS)]:
            self.setUp()
            self.hub.two_days()
            self.hub.add(6, left, jobs=jobs, conclusion="cancelled")
            self.assertEqual(self.turn(), {})

    def test_one_started_again_too_often_isnt_clean_and_stops_nobody(self):
        self.hub.two_days()
        self.hub.add(6, names(), jobs=JOBS * 15)
        self.hub.add(7, names("160.0.1.1"))
        self.assertEqual(self.turn(), {})
        self.assertEqual({one["run"] for one in self.results()}, set(range(1, 8)), "the next is read all the same")

    def test_after_losing_its_results_it_says_nothing_until_it_has_read_them_all(self):
        for n in range(40):
            self.hub.add(1 + n, names(), at=NOW - (39 - n) * 12 * HOUR)
        self.places.state.write_text("{")
        self.assertEqual(self.turn(), {})
        self.assertEqual(self.turn(), {"1": [159]})

    def test_it_never_asks_more_than_github_answers(self):
        for kind in ("schedule", "workflow_dispatch"):
            self.setUp()
            for n in range(60):
                self.hub.add(1 + n, names(), at=NOW - (59 - n) * 12 * HOUR, event=kind)
            for _ in range(4):
                self.hub.asked.clear()
                self.turn()
                self.assertLessEqual(len(self.hub.asked), games.ASKED_AT_MOST)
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
