"""Offline tests for box/games-word.py: GitHub is a table of made-up answers."""

import importlib.util
import json
import pathlib
import tempfile
import unittest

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
        self.assertEqual(read, {"walls": 1, "version": "159.0.4402.78", "clean": 5, "of": 5, "view": "stable"})

    def test_anything_else_is_none(self):
        good = "held_walls-1_159.0.4402.78_5-of-5_stable_windows-latest_try-1"
        for odd in ["", "game-inside-trial", good + "x\n", good.replace("5-of-5", "6-of-5"), good.replace("5-of-5", "0-of-0"),
                    good.replace("stable", "mine"), good.replace("stable", "refused"), good.replace("159.0.4402.78", "159"), good.replace("5-of-5", "99-of-99")]:
            self.assertIsNone(games.read_name(odd), odd)


class Hub:
    """What GitHub answers, and what it was asked."""

    def __init__(self):
        self.runs, self.artifacts, self.asked, self.down = [], {}, [], False

    def add(self, run, names, event="schedule", branch="main", attempt=1, at="2027-01-15T08:00:00Z"):
        self.runs = [r for r in self.runs if r["id"] != run]
        self.runs.insert(0, {"id": run, "event": event, "head_branch": branch, "status": "completed", "run_attempt": attempt})
        kept = self.artifacts.setdefault(run, [])
        kept += [{"id": run * 100 + len(kept) + n, "name": name, "created_at": at} for n, name in enumerate(names)]

    def __call__(self, path):
        self.asked.append(path)
        if self.down:
            raise OSError("no network")
        if "/artifacts" in path:
            return {"artifacts": self.artifacts[int(path.split("/runs/")[1].split("/")[0])]}
        return {"workflow_runs": self.runs}


class Whole(unittest.TestCase):
    NAME = "held_walls-1_159.0.4402.78_5-of-5_stable_windows-latest_try-1"

    def setUp(self):
        kept = tempfile.TemporaryDirectory()
        self.addCleanup(kept.cleanup)
        folder = pathlib.Path(kept.name)
        (folder / "out").mkdir()
        self.places = games.Places(state=folder / "results.json", by_hand=folder / "by-hand.json", out=[folder / "out", folder / "not-there"])
        self.hub = Hub()

    def word(self):
        return json.loads((self.places.out[0] / "word.json").read_text())

    def test_what_is_seen_once_is_kept_and_not_asked_for_again(self):
        self.hub.add(1, [self.NAME, "something-else"])
        games.turn(self.places, self.hub, NOW)
        games.turn(self.places, self.hub, NOW)
        self.assertEqual(sum("/artifacts" in path for path in self.hub.asked), 1)
        self.assertEqual(len(json.loads(self.places.state.read_text())["results"]), 1)

    def test_a_run_tried_again_hides_nothing(self):
        self.hub.add(1, [self.NAME.replace("5-of", "4-of")])
        games.turn(self.places, self.hub, NOW)
        self.hub.add(1, [self.NAME.replace("try-1", "try-2")], attempt=2)
        games.turn(self.places, self.hub, NOW)
        clean = [r["clean"] for r in json.loads(self.places.state.read_text())["results"]]
        self.assertEqual(clean, [4, 5])

    def test_only_runs_by_the_clock_on_main_count(self):
        self.hub.add(1, [self.NAME], event="pull_request")
        self.hub.add(2, [self.NAME], event="workflow_dispatch")
        self.hub.add(3, [self.NAME], branch="mine")
        games.turn(self.places, self.hub, NOW)
        self.assertEqual(json.loads(self.places.state.read_text())["results"], [])

    def test_off_by_hand_wins_and_needs_no_network(self):
        self.places.state.write_text(json.dumps({"runs": [], "results": twenty("159.0.1.1")}))
        games.turn(self.places, self.hub, NOW)
        self.assertEqual(self.word(), {"v": 1, "made": NOW, "off": [], "windows": {"1": [159]}})
        self.hub.down = True
        games.by_hand(self.places, "off", "windows")
        games.turn(self.places, self.hub, NOW + 1)
        self.assertEqual(self.word(), {"v": 1, "made": NOW + 1, "off": ["windows"], "windows": {}})
        games.by_hand(self.places, "auto", "windows")
        games.turn(self.places, self.hub, NOW + 2)
        self.assertEqual(self.word()["windows"], {"1": [159]})

    def test_off_is_out_before_github_is_asked(self):
        self.places.state.write_text(json.dumps({"runs": [], "results": twenty("159.0.1.1")}))
        games.by_hand(self.places, "off", "windows")
        seen = []

        def slow(path):
            seen.append(self.word()["off"])
            raise OSError("no network")

        games.turn(self.places, slow, NOW)
        self.assertEqual(seen, [["windows"]])

    def test_what_cant_be_read_by_hand_turns_everything_off(self):
        self.places.state.write_text(json.dumps({"runs": [], "results": twenty("159.0.1.1")}))
        for odd in ["{", "[]", '{"off": "windows"}', '{"off": ["windows", 3]}']:
            self.places.by_hand.write_text(odd)
            games.turn(self.places, self.hub, NOW)
            self.assertEqual(self.word(), {"v": 1, "made": NOW, "off": ["macos", "windows"], "windows": {}}, odd)

    def test_results_that_are_spoilt_are_read_anew(self):
        self.places.state.write_text("{")
        self.hub.add(1, [self.NAME])
        games.turn(self.places, self.hub, NOW)
        self.assertEqual(len(json.loads(self.places.state.read_text())["results"]), 1)


if __name__ == "__main__":
    unittest.main(verbosity=0)
