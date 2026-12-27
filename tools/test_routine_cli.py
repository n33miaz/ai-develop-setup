"""The command line: arguments, options and usage errors."""

import contextlib
import io
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import routine  # noqa: E402
from routine_testkit import SHA, cp, run_cli  # noqa: E402


class ParsePrArg(unittest.TestCase):
    """Tests for parse_pr_arg function."""

    def test_simple_number(self):
        repo, num = routine.parse_pr_arg("123")
        self.assertEqual(repo, routine.GITHUB_REPO)
        self.assertEqual(num, 123)

    def test_owner_repo_hash(self):
        repo, num = routine.parse_pr_arg("owner/repo#456")
        self.assertEqual(repo, "owner/repo")
        self.assertEqual(num, 456)


class CommandLineInterface(unittest.TestCase):
    """Tests for CLI argument parsing."""

    def test_threads_help(self):
        with self.assertRaises(SystemExit):
            routine.cmd_threads(["--help"])

    def test_ci_help(self):
        with self.assertRaises(SystemExit):
            routine.cmd_ci(["--help"])

    def test_lanes_help(self):
        with self.assertRaises(SystemExit):
            routine.cmd_lanes(["--help"])

    def test_issues_help(self):
        with self.assertRaises(SystemExit):
            routine.cmd_issues(["--help"])

    def test_orient_help(self):
        with self.assertRaises(SystemExit):
            routine.cmd_orient(["--help"])

    def test_main_unknown_command(self):
        with self.assertRaises(SystemExit):
            routine.main(["unknown"])


class UsageErrors(unittest.TestCase):
    def test_non_numeric_arguments_exit_2(self):
        for fn, argv in ((routine.cmd_threads, ["abc"]), (routine.cmd_ci, ["abc"]), (routine.cmd_ci, ["x", "--run"])):
            with self.subTest(argv=argv), mock.patch.object(routine, "get_gh_token") as tok, \
                    contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as cm:
                    fn(argv)
                self.assertEqual(cm.exception.code, 2)
                tok.assert_not_called()


class RepositoryAndBaseOptions(unittest.TestCase):
    def test_repo_option_reaches_every_call(self):
        for argv in (["ci", "1"], ["issues"], ["threads", "1"]):
            with self.subTest(argv=argv):
                _, _, _, calls = run_cli(routine.main, argv + ["--repo", "o/r"], lambda a: cp(SHA if "/pulls/1" in a[1] else ""))
                self.assertTrue(calls)
                for call in calls:
                    self.assertTrue("repos/o/r/" in call[1] or "owner=o" in call, call)

    def test_malformed_repo_is_a_usage_error(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as cm:
            routine.main(["issues", "--repo", "o"])
        self.assertEqual(cm.exception.code, 2)

    def test_base_option_is_the_compared_ref(self):
        with tempfile.TemporaryDirectory() as d:
            git = ["git", "-C", d, "-c", "user.name=t", "-c", "user.email=t@e.x"]
            for cmd in (["init", "-q"], ["commit", "-q", "--allow-empty", "-m", "a"], ["branch", "trunk"],
                        ["commit", "-q", "--allow-empty", "-m", "b"]):
                subprocess.run(git + cmd, check=True, capture_output=True)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(routine.main(["orient", d, "--base", "trunk"]), 0)
        self.assertIn("Ahead: 1, Behind: 0", out.getvalue())
        self.assertNotIn("origin/develop", out.getvalue())


class GitArguments(unittest.TestCase):
    def test_option_like_base_is_a_usage_error(self):
        for command in ("orient", "lanes"):
            with self.subTest(command=command), mock.patch.object(routine, "_run", return_value=cp()) as run, \
                    mock.patch.object(routine, "get_gh_token", return_value="t"), \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as cm:
                    routine.main([command, "--base=--output=x"])
                self.assertEqual(cm.exception.code, 2)
                run.assert_not_called()

    def test_non_decimal_digit_is_a_usage_error(self):
        for value in ("\u00b2", "o/r#\u00b2", "0"):
            with self.subTest(value=ascii(value)), contextlib.redirect_stderr(io.StringIO()), \
                    mock.patch.object(routine, "get_gh_token", return_value="t"), \
                    mock.patch.object(routine, "run_gh", return_value=cp()), \
                    contextlib.redirect_stdout(io.StringIO()):
                with self.assertRaises(SystemExit) as cm:
                    routine.main(["threads", value])
                self.assertEqual(cm.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
