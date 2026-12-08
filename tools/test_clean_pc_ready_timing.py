import io
import json
import unittest
from contextlib import redirect_stdout

import clean_pc_ready_timing as probe


class FakeClock:
    def __init__(self):
        self.now = 100.0
        self.sleeps = 0

    def __call__(self):
        return self.now

    def sleep(self, seconds):
        self.sleeps += 1
        self.now += seconds


class FakeProcess:
    """Synthetic process state: exits with `code` once the clock reaches `exit_at`, or never."""

    def __init__(self, clock, code=None, exit_at=None):
        self.clock = clock
        self.code = code
        self.exit_at = exit_at
        self.terminated = False
        self.killed = False
        self.ignore_terminate = False

    def poll(self):
        if self.terminated and not self.ignore_terminate:
            return -15
        if self.killed:
            return -9
        if self.exit_at is not None and self.clock() >= self.exit_at:
            return self.code
        return None

    def terminate(self):
        self.terminated = True

    def kill(self):
        self.killed = True


def run(code=None, after=None, deadline=60, grace=5, **extra):
    clock = FakeClock()
    process = FakeProcess(clock, code, None if after is None else clock.now + after)
    for key, value in extra.items():
        setattr(process, key, value)
    commands = []

    def spawn(command):
        commands.append(command)
        return process

    result = probe.measure("ads-launcher.exe", deadline, grace, clock=clock, sleep=clock.sleep, spawn=spawn)
    return result, process, commands, clock


class MeasureTests(unittest.TestCase):
    def test_ready_reports_elapsed_from_launch_to_exit(self):
        result, process, commands, _ = run(code=0, after=2.5)
        self.assertEqual(result["status"], "ready")
        self.assertEqual(result["exit_code"], 0)
        self.assertGreaterEqual(result["elapsed_ms"], 2500)
        self.assertLess(result["elapsed_ms"], 2600)
        self.assertEqual(commands, [["ads-launcher.exe", "--check-ready", "60"]])
        self.assertFalse(process.terminated)

    def test_timer_starts_before_spawn(self):
        clock = FakeClock()

        def slow_spawn(command):
            clock.now += 3.0
            return FakeProcess(clock, 0, clock.now)

        result = probe.measure("x", 60, clock=clock, sleep=clock.sleep, spawn=slow_spawn)
        self.assertEqual(result["elapsed_ms"], 3000)

    def test_config_is_forwarded(self):
        clock = FakeClock()
        seen = []
        probe.measure("x", 30, config="c.toml", clock=clock, sleep=clock.sleep,
                      spawn=lambda command: seen.append(command) or FakeProcess(clock, 0, clock.now))
        self.assertEqual(seen, [["x", "--check-ready", "30", "--config", "c.toml"]])

    def test_launcher_refusal_is_not_ready(self):
        result, _, _, _ = run(code=1, after=60)
        self.assertEqual(result["status"], "not_ready")
        self.assertEqual(result["exit_code"], 1)

    def test_undocumented_exit_code_is_an_error(self):
        result, _, _, _ = run(code=3, after=1)
        self.assertEqual(result["status"], "error")
        self.assertEqual(result["exit_code"], 3)

    def test_hung_process_times_out_and_is_stopped(self):
        result, process, _, _ = run(deadline=10, grace=2)
        self.assertEqual(result["status"], "timeout")
        self.assertIsNone(result["exit_code"])
        self.assertGreaterEqual(result["elapsed_ms"], 12000)
        self.assertLess(result["elapsed_ms"], 12100)
        self.assertTrue(process.terminated)
        self.assertFalse(process.killed)

    def test_process_ignoring_terminate_is_killed(self):
        result, process, _, _ = run(deadline=1, grace=0, ignore_terminate=True)
        self.assertEqual(result["status"], "timeout")
        self.assertTrue(process.killed)

    def test_exit_just_inside_the_limit_still_counts(self):
        result, _, _, _ = run(code=0, after=64.9, deadline=60, grace=5)
        self.assertEqual(result["status"], "ready")

    def test_spawn_failure_is_an_error(self):
        def boom(command):
            raise FileNotFoundError("missing")

        clock = FakeClock()
        result = probe.measure("x", 5, clock=clock, sleep=clock.sleep, spawn=boom)
        self.assertEqual(result, {"status": "error", "exit_code": None, "elapsed_ms": 0})

    def test_invalid_deadline_and_grace_are_refused(self):
        for deadline in (0, -1, 1.5, True, "60"):
            with self.assertRaises(ValueError):
                probe.measure("x", deadline, spawn=lambda c: None)
        with self.assertRaises(ValueError):
            probe.measure("x", 5, -1, spawn=lambda c: None)


class MainTests(unittest.TestCase):
    def run_main(self, result):
        out = io.StringIO()
        original = probe.measure
        probe.measure = lambda *args: result
        try:
            with redirect_stdout(out):
                code = probe.main(["--launcher", "x", "--deadline", "7"])
        finally:
            probe.measure = original
        return code, json.loads(out.getvalue())

    def test_exit_code_follows_status(self):
        for status, expected in (("ready", 0), ("not_ready", 1), ("timeout", 1), ("error", 1)):
            result = {"status": status, "exit_code": None, "elapsed_ms": 5}
            code, printed = self.run_main(result)
            self.assertEqual((code, printed), (expected, result))


if __name__ == "__main__":
    unittest.main()
