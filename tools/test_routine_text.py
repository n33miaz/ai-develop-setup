"""Text the routine commands read and print: log parsing, output caps and decoding."""

import contextlib
import io
import subprocess
import sys
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import routine  # noqa: E402
from routine_testkit import cp, run_cli  # noqa: E402


class ParseFailedLog(unittest.TestCase):
    """Tests for parse_failed_log function."""

    def test_simple_error(self):
        log = """Some output
##[error] Test failed: expected 1 got 2
More output"""
        context, errors = routine.parse_failed_log(log)
        self.assertEqual(context, ["Some output"])
        self.assertEqual(errors, ["##[error] Test failed: expected 1 got 2"])

    def test_multiple_errors(self):
        log = """Line 1
Line 2
##[error] First error
##[error] Second error
Line after"""
        context, errors = routine.parse_failed_log(log)
        self.assertEqual(context, ["Line 1", "Line 2"])
        self.assertEqual(errors, ["##[error] First error", "##[error] Second error"])

    def test_context_limit_10_lines(self):
        lines = [f"Line {i}" for i in range(15)]
        log = "\n".join(lines) + "\n##[error] Error at end"
        context, errors = routine.parse_failed_log(log)
        # Should only get last 10 lines before error
        self.assertEqual(len(context), 10)
        self.assertEqual(context[0], "Line 5")

    def test_no_error(self):
        log = """Just some output
More output"""
        context, errors = routine.parse_failed_log(log)
        self.assertEqual(context, [])
        self.assertEqual(errors, [])

    def test_empty_log(self):
        context, errors = routine.parse_failed_log("")
        self.assertEqual(context, [])
        self.assertEqual(errors, [])


class CapLines(unittest.TestCase):
    """Tests for cap_lines function."""

    def test_no_capping_needed(self):
        text = "line1\nline2\nline3"
        result = routine.cap_lines(text, 10, 100)
        self.assertEqual(result, text)

    def test_line_capping(self):
        text = "\n".join(f"line{i}" for i in range(15))
        result = routine.cap_lines(text, 5, 100)
        lines = result.splitlines()
        self.assertEqual(len(lines), 5)  # marker counts toward the cap
        self.assertTrue(lines[-1].startswith("... ("))

    def test_width_capping(self):
        text = "x" * 250
        result = routine.cap_lines(text, 10, 200)
        self.assertEqual(len(result), 200)  # ellipsis counts toward the width
        self.assertTrue(result.endswith("…"))

    def test_both_capping(self):
        text = "\n".join("x" * 250 for _ in range(15))
        result = routine.cap_lines(text, 5, 200)
        lines = result.splitlines()
        self.assertEqual(len(lines), 5)
        for line in lines:
            self.assertLessEqual(len(line), 200)

    def test_empty_string(self):
        result = routine.cap_lines("", 10, 100)
        self.assertEqual(result, "")

    def test_single_line(self):
        result = routine.cap_lines("hello", 10, 100)
        self.assertEqual(result, "hello")


class StepNames(unittest.TestCase):
    def test_postgresql_group_is_not_post(self):
        log = "##[group]Run PostgreSQL tests\n##[error] db failed\n##[endgroup]\n"
        self.assertEqual(routine.parse_failed_log(log)[1], ["##[error] db failed"])

    def test_cleanup_word_inside_a_name_keeps_errors(self):
        for name in (
            "Verify post-update health", "Test HTTP POST", "POST /login returns 200",
            "Run session cleanup tests", "Cleanup session tests", "Check teardown order",
        ):
            with self.subTest(step=name):
                log = f"ci\t{name}\t2026-12-20T00:00:01Z ##[error]exit 1\n"
                self.assertEqual(routine.parse_failed_log(log)[1], log.splitlines())
            with self.subTest(group=name):
                log = f"##[group]{name}\n##[error]exit 1\n##[endgroup]\n"
                self.assertEqual(routine.parse_failed_log(log)[1], ["##[error]exit 1"])


class CapMarkers(unittest.TestCase):
    def test_markers_respect_both_caps(self):
        lines = routine.cap_lines("abcdef\nabcdef\nabcdef", 1, 3).splitlines()
        self.assertEqual(len(lines), 1)
        self.assertLessEqual(max(len(x) for x in lines), 3)


class AnnotationErrors(unittest.TestCase):
    def test_workflow_command_error_detected(self):
        _, errors = routine.parse_failed_log("step\n::error file=a.py,line=1::boom\n")
        self.assertEqual(errors, ["::error file=a.py,line=1::boom"])


class LogBytes(unittest.TestCase):
    def test_output_is_decoded_without_newline_translation(self):
        code = "import sys; sys.stdout.buffer.write(b'a\\rb\\r\\nc')"
        self.assertEqual(routine._run([sys.executable, "-c", code]).stdout, "a\rb\r\nc")

    def test_only_a_line_feed_ends_a_log_line(self):
        for char in ("\r", "\f", "\u2028", "\u0085"):
            with self.subTest(char=ascii(char)):
                log = f"job\tstep\tbefore{char}##[error]echoed\r\njob\tstep\t##[error]real\r\n"
                self.assertEqual(routine.parse_failed_log(log), (
                    [f"job\tstep\tbefore{char}##[error]echoed"], ["job\tstep\t##[error]real"]))


class ControlCharacters(unittest.TestCase):
    def test_removed_before_the_width_is_counted(self):
        cases = {
            "\x1b[1;31mred\x1b[0m": "red",
            "\x1b]8;;https://e.x\x1b\\link\x1b]8;;\x07": "link",
            "\x1b]0;unterminated": "0;unterminated",
            "a\rb\fc\x00d\u2028e\u0085f": "abcdef",
            "job\tstep": "job step",
        }
        for text, expected in cases.items():
            with self.subTest(text=ascii(text)):
                self.assertEqual(routine.cap_lines(text, 1, len(expected)), expected)


class CleanupOnlyFailure(unittest.TestCase):
    def test_job_that_failed_only_in_cleanup_keeps_its_errors(self):
        cleanup = {"a\tPost Cache", "b\tPost Cache"}
        log = ("a\tBuild\t##[error]real\na\tPost Cache\t##[error]noise\n"
               "b\tPost Cache\t##[error]cache upload failed\n")
        self.assertEqual(routine.parse_failed_log(log, cleanup)[1],
                         ["a\tBuild\t##[error]real", "b\tPost Cache\t##[error]cache upload failed"])


class HeadlineTime(unittest.TestCase):
    def test_long_line_of_separators_is_matched_quickly(self):
        start = time.perf_counter()
        routine.comment_headline("|" * 16000 + "x")
        self.assertLess(time.perf_counter() - start, 2.0)


class Utf8Boundary(unittest.TestCase):
    def test_run_gh_decodes_utf8(self):
        code = "import sys; sys.stdout.buffer.write('revis\\u00e3o'.encode('utf-8'))"
        with mock.patch.object(routine, "GH_CMD", [sys.executable, "-c", code]):
            self.assertEqual(routine.run_gh([]).stdout, "revis\u00e3o")


class AuditRegressions(unittest.TestCase):
    def test_output_survives_legacy_console_encoding(self):
        env = {k: v for k, v in __import__("os").environ.items() if k != "PYTHONUTF8"}
        env["PYTHONIOENCODING"] = "cp850"
        code = "import routine; routine.configure_output(); print('a\u2026b\u4e2d')"
        result = subprocess.run(
            [sys.executable, "-c", code], cwd=str(Path(routine.__file__).parent), env=env, capture_output=True
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_error_marker_inside_paths_or_echoed_scripts_is_not_an_error(self):
        log = (
            "test storage::error::x ... ok\n"
            "job\tstep\t2026-01-01T00:00:00.0Z echo \"::error::job failed\"\n"
            "real cause\n"
            "job\tstep\t2026-01-01T00:00:01.0Z ##[error] boom"
        )
        context, errors = routine.parse_failed_log(log)
        self.assertEqual(len(errors), 1)
        self.assertIn("real cause", context)

    def test_workflow_command_error_still_detected(self):
        _, errors = routine.parse_failed_log("x\n::error::bad\n::error file=a::b")
        self.assertEqual(len(errors), 2)

    def test_bare_worktree_not_probed_with_status(self):
        porcelain = "worktree C:/bare\nbare\n\n"
        seen = []

        def fake_run(cmd, env=None, cwd=None):
            seen.append(cmd)
            return cp(porcelain) if "worktree" in cmd else cp(rc=128, stderr="fatal")

        with mock.patch.object(routine, "_run", side_effect=fake_run):
            rc, out, _, _ = run_cli(routine.cmd_lanes, [], lambda a: cp(""))
        self.assertEqual(rc, 0)
        self.assertNotIn("status unavailable", out)

    def test_bom_prefixed_first_line_error_is_detected(self):
        _, errors = routine.parse_failed_log("job\tstep\t\ufeff2026-12-12T22:54:10.3Z ##[error]boom")
        self.assertEqual(len(errors), 1)

    def test_auth_failure_exits_cleanly(self):
        out, errio = io.StringIO(), io.StringIO()
        with mock.patch.object(routine, "get_gh_token", side_effect=RuntimeError("gh auth token failed")), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(errio):
            rc = routine.main(["ci", "1"])
        err = errio.getvalue()
        self.assertEqual(rc, 1)
        self.assertIn("gh auth token failed", err)

    def test_lanes_lists_worktrees_when_auth_fails(self):
        porcelain = "worktree C:/w\nHEAD abc\nbranch refs/heads/x\n\n"

        def fake_run(cmd, env=None, cwd=None):
            return cp(porcelain) if "worktree" in cmd else cp(rc=128, stderr="fatal")

        o, e = io.StringIO(), io.StringIO()
        with mock.patch.object(routine, "_run", side_effect=fake_run), \
                mock.patch.object(routine, "get_gh_token", side_effect=RuntimeError("no auth")), \
                contextlib.redirect_stdout(o), contextlib.redirect_stderr(e):
            rc = routine.cmd_lanes([])
        out, err = o.getvalue(), e.getvalue()
        self.assertEqual(rc, 1)
        self.assertIn("C:/w", out)
        self.assertIn("no auth", err)


if __name__ == "__main__":
    unittest.main()
