import io
import json
import subprocess
import unittest
from contextlib import redirect_stderr
from pathlib import Path

import role_hook_timing as timing


def answer(decision):
    output = {"hookEventName": "PreToolUse", "permissionDecision": decision}
    return json.dumps({"hookSpecificOutput": output}).encode()


class SummarizeTests(unittest.TestCase):
    def test_statistics_do_not_depend_on_the_order(self):
        expected = {
            "runs": 4,
            "min_ms": 1.0,
            "median_ms": 2.5,
            "p95_ms": 10.0,
            "max_ms": 10.0,
            "mean_ms": 4.0,
        }
        self.assertEqual(timing.summarize([10.0, 1.0, 3.0, 2.0]), expected)

    def test_p95_is_the_nearest_rank(self):
        for count, rank in ((1, 1), (19, 19), (20, 19), (21, 20), (100, 95), (200, 190)):
            with self.subTest(count=count):
                samples = [float(value) for value in range(1, count + 1)]
                self.assertEqual(timing.summarize(samples)["p95_ms"], float(rank))

    def test_one_slow_run_moves_the_maximum_and_not_the_median(self):
        summary = timing.summarize([5.0] * 99 + [500.0])
        self.assertEqual((summary["median_ms"], summary["p95_ms"]), (5.0, 5.0))
        self.assertEqual((summary["max_ms"], summary["mean_ms"]), (500.0, 9.95))

    def test_times_are_rounded_to_hundredths(self):
        self.assertEqual(timing.summarize([1.23456])["median_ms"], 1.23)

    def test_no_samples_is_an_error(self):
        with self.assertRaises(ValueError):
            timing.summarize([])


class MeasureTests(unittest.TestCase):
    def setUp(self):
        self.now = 0.0
        self.calls = []

    def measure(self, seconds, runs, warmup, code=0, stdout=answer("deny"), stderr=b""):
        def run(command, **options):
            self.calls.append((command, options))
            self.assertEqual(list(Path(options["cwd"]).iterdir()), [])
            self.now += seconds[len(self.calls) - 1]
            return subprocess.CompletedProcess(command, code, stdout, stderr)

        return timing.measure("hook", runs, warmup, "audit", 3, clock=lambda: self.now, run=run)

    def test_warmup_runs_are_not_counted(self):
        samples = self.measure([8.0, 0.25, 0.5], runs=2, warmup=1)
        self.assertEqual(samples, [250.0, 500.0])

    def test_each_run_sends_a_denied_call_from_a_temporary_folder(self):
        self.measure([1.0], runs=1, warmup=0)
        command, options = self.calls[0]
        self.assertEqual(command[1:], ["--role", "audit"])
        call = json.loads(options["input"])
        self.assertEqual(call["tool_input"], {"command": "gh pr merge"})
        self.assertEqual(call["cwd"], options["cwd"])
        self.assertFalse(Path(options["cwd"]).exists())

    def test_a_silent_run_is_not_a_sample(self):
        # A check that panics exits 0 and prints nothing, like a program that does nothing.
        with self.assertRaises(RuntimeError):
            self.measure([1.0], runs=1, warmup=0, stdout=b"")

    def test_one_silent_run_after_good_ones_stops_the_measurement(self):
        outputs = iter([answer("deny"), answer("deny"), b""])

        def run(command, **options):
            return subprocess.CompletedProcess(command, 0, next(outputs), b"")

        with self.assertRaisesRegex(RuntimeError, "run 3 "):
            timing.measure("hook", 2, 1, "audit", 3, run=run)

    def test_a_run_without_the_expected_denial_stops_the_measurement(self):
        outcomes = (
            {"code": 1},
            {"stderr": b"not checked"},
            {"stdout": b"{}"},
            {"stdout": b"[]"},
            {"stdout": b"deny"},
            {"stdout": answer("allow")},
        )
        for outcome in outcomes:
            with self.subTest(outcome=outcome), self.assertRaises(RuntimeError):
                self.calls.clear()
                self.measure([1.0], runs=1, warmup=0, **outcome)


class MainTests(unittest.TestCase):
    def test_a_missing_hook_fails_without_showing_its_path(self):
        errors = io.StringIO()
        with redirect_stderr(errors):
            code = timing.main(["--hook", "missing-folder/missing-hook", "--runs", "1"])
        self.assertEqual(code, 1)
        self.assertNotIn("missing-hook", errors.getvalue())

    def test_run_counts_below_the_minimum_are_refused(self):
        for option, value in (("--runs", "0"), ("--warmup", "-1"), ("--timeout", "0")):
            with self.subTest(option=option), redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit):
                    timing.main(["--hook", "hook", option, value])


if __name__ == "__main__":
    unittest.main()
