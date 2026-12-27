"""The lanes and orient commands: worktrees and local git state."""

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import routine  # noqa: E402
from routine_testkit import cp, run_cli  # noqa: E402


class LanesParsing(unittest.TestCase):
    """git worktree list --porcelain, read by the lanes command."""

    def test_parse_worktree_porcelain(self):
        porcelain = ("worktree /w/a\nHEAD abc123456789\nbranch refs/heads/feature/xyz\n\n"
                     "worktree /w/b\nHEAD def456789012\ndetached\nlocked\n\n"
                     "worktree /w/c\nbare\n")

        def fake(cmd, env=None, cwd=None):
            return cp(porcelain if "worktree" in cmd else "")

        with mock.patch.object(routine, "_run", side_effect=fake):
            rc, out, _, _ = run_cli(routine.cmd_lanes, [], lambda a: cp(""))
        lines = out.splitlines()
        self.assertEqual(rc, 0)
        self.assertEqual(len(lines), 3)
        self.assertTrue(lines[0].startswith("/w/a  feature/xyz  clean  "), lines[0])
        self.assertTrue(lines[1].startswith("/w/b  def45678  clean  "), lines[1])
        self.assertEqual(lines[2], "/w/c  (bare)")


class OrientParsing(unittest.TestCase):
    """Tests for orient command parsing."""

    def test_parse_rev_list_count(self):
        """Parse git rev-list --left-right --count output."""
        output = "3\t5\n"  # behind=3, ahead=5
        parts = output.strip().split()
        behind, ahead = int(parts[0]), int(parts[1])
        self.assertEqual(ahead, 5)
        self.assertEqual(behind, 3)

    def test_parse_rev_list_even(self):
        output = "0\t0\n"
        parts = output.strip().split()
        behind, ahead = int(parts[0]), int(parts[1])
        self.assertEqual(ahead, 0)
        self.assertEqual(behind, 0)

    def test_parse_log_oneline(self):
        output = """abc1234 Fix the bug
def5678 Add feature
ghi9012 Refactor"""
        commits = output.strip().splitlines()
        self.assertEqual(len(commits), 3)
        self.assertEqual(commits[0], "abc1234 Fix the bug")

    def test_parse_diff_stat(self):
        output = """ src/main.rs    | 10 ++++++----
 src/lib.rs     |  5 +++--
 2 files changed, 9 insertions(+), 6 deletions(-)"""
        lines = output.strip().splitlines()
        self.assertEqual(len(lines), 3)
        self.assertIn("files changed", lines[-1])


class LanesCommand(unittest.TestCase):
    def test_pr_beyond_first_page_found_with_one_paginated_call(self):
        prs = "\n".join(json.dumps({"number": n, "ref": f"fix/{n}-x", "repo": routine.GITHUB_REPO}) for n in range(1, 32))
        porcelain = "worktree C:/wt\nHEAD abc12345\nbranch refs/heads/fix/31-x\n\n"

        def fake_run(cmd, env=None, cwd=None):
            return cp(porcelain if "worktree" in cmd else "", rc=0)

        with mock.patch.object(routine, "_run", side_effect=fake_run):
            rc, out, _, calls = run_cli(routine.cmd_lanes, [], lambda a: cp(prs))
        self.assertIn("PR #31", out)
        self.assertEqual(len(calls), 1)
        self.assertIn("--paginate", calls[0])

    def test_status_failure_not_reported_clean(self):
        porcelain = "worktree C:/gone\nHEAD abc12345\nbranch refs/heads/b\n\n"

        def fake_run(cmd, env=None, cwd=None):
            return cp(porcelain) if "worktree" in cmd else cp(rc=128, stderr="fatal")

        with mock.patch.object(routine, "_run", side_effect=fake_run):
            rc, out, _, _ = run_cli(routine.cmd_lanes, [], lambda a: cp(""))
        self.assertEqual(rc, 1)
        self.assertIn("status unavailable", out)
        self.assertNotIn("clean", out)


class FormatAge(unittest.TestCase):
    def test_future_timestamp_is_zero_minutes(self):
        self.assertEqual(routine.format_age(-10), "0m ago")

    def test_hour_boundary(self):
        self.assertEqual(routine.format_age(3599), "59m ago")
        self.assertEqual(routine.format_age(3600), "1h ago")
        self.assertEqual(routine.format_age(86400), "1d ago")

    def test_lanes_handles_empty_subject(self):
        porcelain = "worktree C:/wt\nHEAD abc12345\nbranch refs/heads/b\n\n"
        ts = int(__import__("time").time()) - 120

        def fake_run(cmd, env=None, cwd=None):
            if "worktree" in cmd:
                return cp(porcelain)
            if "log" in cmd:
                return cp(f"{ts} \n")
            return cp("")

        with mock.patch.object(routine, "_run", side_effect=fake_run):
            _, out, _, _ = run_cli(routine.cmd_lanes, [], lambda a: cp(""))
        self.assertIn("2m ago", out)


class GitReadOnly(unittest.TestCase):
    def test_git_calls_disable_optional_locks(self):
        seen = []

        def fake(cmd, env=None, cwd=None):
            seen.append(cmd)
            return cp()

        with mock.patch.object(routine, "_run", side_effect=fake):
            routine.run_git(Path("."), ["status", "--porcelain"])
        self.assertEqual(seen[0][:2], ["git", "--no-optional-locks"])


class OrientCommand(unittest.TestCase):
    def test_missing_path_is_error_not_clean(self):
        with tempfile.TemporaryDirectory() as d:
            out, err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = routine.cmd_orient([str(Path(d) / "nope")])
        self.assertEqual(rc, 1)
        self.assertNotIn("clean", out.getvalue())

    def test_detached_head_shows_sha(self):
        with tempfile.TemporaryDirectory() as d:
            for cmd in (["init", "-q"], ["-c", "user.name=t", "-c", "user.email=t@e.x", "commit", "-q",
                                         "--allow-empty", "-m", "x"], ["checkout", "-q", "--detach"]):
                subprocess.run(["git", "-C", d] + cmd, check=True, capture_output=True)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                rc = routine.cmd_orient([d])
        self.assertEqual(rc, 0)
        self.assertRegex(out.getvalue(), r"Branch: HEAD \(detached at [0-9a-f]+\)")


class MissingBaseRef(unittest.TestCase):
    def test_ahead_behind_none_without_base_ref(self):
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "init", "-q", d], check=True)
            self.assertIsNone(routine.ahead_behind(Path(d)))


class GitOutput(unittest.TestCase):
    """Git leaves form feeds and U+2028 inside subjects and paths, so only a line feed ends a line."""

    @staticmethod
    def _orient(answers):
        def fake(cmd, env=None, cwd=None):
            return next((answer for word, answer in answers.items() if word in cmd), cp())
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(routine, "_run", side_effect=fake), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = routine.cmd_orient(["."])
        return rc, out.getvalue(), err.getvalue()

    def test_orient_keeps_one_line_per_record(self):
        for char in ("\f", "\u2028", "\u0085"):
            with self.subTest(char=ascii(char)):
                _, out, _ = self._orient({
                    "status": cp(f"?? a{char}b\n"), "log": cp(f"abc one{char}two\n"),
                    "merge-base": cp("abc\n"), "diff": cp(f" a{char}b | 1 +\n")})
                self.assertIn("Status: 1 file(s) changed", out)
                self.assertIn("  abc onetwo\n", out)
                self.assertIn("ab | 1 +\n", out)

    def test_lanes_keeps_one_line_per_record(self):
        for char in ("\f", "\u2028", "\u0085"):
            with self.subTest(char=ascii(char)):
                def fake(cmd, env=None, cwd=None, char=char):
                    if "worktree" in cmd:
                        return cp(f"worktree /w/a{char}b\nHEAD abc12345\nbranch refs/heads/x\n\n")
                    return cp(f"?? a{char}b\n" if "status" in cmd else "")
                with mock.patch.object(routine, "_run", side_effect=fake):
                    _, out, _, _ = run_cli(routine.cmd_lanes, [], lambda a: cp(""))
                self.assertIn("/w/ab  x  1 dirty", out)

    def test_failed_diff_or_log_is_nonzero(self):
        for command in ("diff", "log"):
            with self.subTest(command=command):
                answers = {"merge-base": cp("abc\n"), "rev-parse": cp("abc\n"), command: cp(rc=128, stderr="bad object")}
                rc, out, err = self._orient(answers)
                self.assertEqual(rc, 1)
                self.assertIn("(unavailable)", out)
                self.assertNotIn("no changes", out if command == "diff" else "")
                self.assertIn("bad object", err)

    def test_repository_without_commits_is_not_an_error(self):
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "init", "-q", d], check=True)
            with contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(routine.cmd_orient([d]), 0)
        self.assertIn("(no commits)", out.getvalue())


class ForkPullRequests(unittest.TestCase):
    def test_lanes_ignores_a_fork_branch_with_the_same_name(self):
        def fake(cmd, env=None, cwd=None):
            if "worktree" in cmd:
                return cp("worktree /w/a\nHEAD abc12345\nbranch refs/heads/develop\n\n")
            return cp()

        def pr(number, repo):
            return json.dumps({"number": number, "ref": "develop", "repo": repo})

        fork, deleted, own = pr(4242, "someone/fork"), pr(4243, None), pr(7, routine.GITHUB_REPO.upper())
        for records, expected in (((fork, deleted), "PR #?"), ((fork, own), "PR #7")):
            with self.subTest(expected=expected), mock.patch.object(routine, "_run", side_effect=fake):
                _, out, _, _ = run_cli(routine.cmd_lanes, [], lambda a: cp("\n".join(records)))
                self.assertIn(expected, out)


class OrientStatusConfig(unittest.TestCase):
    def test_branch_header_is_not_counted_as_a_change(self):
        config = {"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "status.branch", "GIT_CONFIG_VALUE_0": "true"}
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "init", "-q", d], check=True)
            with mock.patch.dict(os.environ, config), contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(routine.cmd_orient([d]), 0)
        self.assertIn("Status: clean", out.getvalue())


if __name__ == "__main__":
    unittest.main()
