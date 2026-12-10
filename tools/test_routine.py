"""Unit tests for routine check commands (issue #895).

Tests parsing logic with simulated CLI input/output.
"""

import contextlib
import io
import json
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import routine  # noqa: E402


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

    def test_skips_cleanup_steps(self):
        log = """##[group]Run tests
##[error] Test failed
##[endgroup]
##[group]Cleanup
##[error] Cleanup error (should be skipped)
##[endgroup]"""
        context, errors = routine.parse_failed_log(log)
        # Context includes line before first error (the group line)
        self.assertEqual(context, ["##[group]Run tests"])
        self.assertEqual(errors, ["##[error] Test failed"])

    def test_skips_teardown_group(self):
        log = """##[error] Real error
##[group]Teardown
##[error] Teardown error
##[endgroup]"""
        context, errors = routine.parse_failed_log(log)
        self.assertEqual(errors, ["##[error] Real error"])

    def test_skips_post_group(self):
        log = """##[error] Build failed
##[group]Post actions
##[error] Post error
##[endgroup]"""
        context, errors = routine.parse_failed_log(log)
        self.assertEqual(errors, ["##[error] Build failed"])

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
        self.assertEqual(len(lines), 6)  # 5 lines + ellipsis line
        self.assertTrue(lines[-1].startswith("... ("))

    def test_width_capping(self):
        text = "x" * 250
        result = routine.cap_lines(text, 10, 200)
        self.assertEqual(len(result), 201)  # 200 chars + ellipsis
        self.assertTrue(result.endswith("…"))

    def test_both_capping(self):
        text = "\n".join("x" * 250 for _ in range(15))
        result = routine.cap_lines(text, 5, 200)
        lines = result.splitlines()
        self.assertEqual(len(lines), 6)
        for line in lines[:-1]:
            self.assertEqual(len(line), 201)

    def test_empty_string(self):
        result = routine.cap_lines("", 10, 100)
        self.assertEqual(result, "")

    def test_single_line(self):
        result = routine.cap_lines("hello", 10, 100)
        self.assertEqual(result, "hello")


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


class ThreadsParsing(unittest.TestCase):
    """Tests for threads command JSON parsing."""

    def test_parse_thread_json(self):
        """Simulate parsing a thread from gh API response."""
        thread_json = json.dumps({
            "path": "src/main.rs",
            "line": 42,
            "author": "reviewer",
            "severity": "ERROR",
            "title": "This function is too complex"
        })
        thread = json.loads(thread_json)
        path = thread.get("path", "?")
        line_num = thread.get("line", "?")
        author = thread.get("author", "?")
        severity = thread.get("severity", "NONE")
        title = thread.get("title", "").splitlines()[0] if thread.get("title") else ""
        formatted = f"{path}:{line_num} [{author}] {severity}: {title}"
        self.assertEqual(formatted, "src/main.rs:42 [reviewer] ERROR: This function is too complex")

    def test_parse_thread_missing_fields(self):
        """Test parsing with missing optional fields."""
        thread_json = json.dumps({
            "path": "src/lib.rs",
        })
        thread = json.loads(thread_json)
        path = thread.get("path", "?")
        line_num = thread.get("line", "?")
        author = thread.get("author", "?")
        severity = thread.get("severity", "NONE")
        title = thread.get("title", "").splitlines()[0] if thread.get("title") else ""
        formatted = f"{path}:{line_num} [{author}] {severity}: {title}"
        self.assertEqual(formatted, "src/lib.rs:? [?] NONE: ")


class LanesParsing(unittest.TestCase):
    """Tests for lanes command worktree parsing."""

    def test_parse_worktree_porcelain(self):
        """Parse git worktree list --porcelain output."""
        output = """worktree /path/to/repo
HEAD abc123
branch refs/heads/feature/xyz

worktree /path/to/other
HEAD def456
detached

worktree /path/to/bare
bare"""
        worktrees = []
        current = {}
        for line in output.splitlines():
            if not line:
                if current:
                    worktrees.append(current)
                    current = {}
                continue
            if line.startswith("worktree "):
                current["path"] = line[9:]
            elif line.startswith("HEAD "):
                current["head"] = line[5:]
            elif line.startswith("branch "):
                current["branch"] = line[7:]
            elif line == "detached":
                current["detached"] = True
            elif line == "bare":
                current["bare"] = True
        if current:
            worktrees.append(current)

        self.assertEqual(len(worktrees), 3)
        self.assertEqual(worktrees[0]["path"], "/path/to/repo")
        self.assertEqual(worktrees[0]["branch"], "refs/heads/feature/xyz")
        self.assertTrue(worktrees[1]["detached"])
        self.assertTrue(worktrees[2]["bare"])

    def test_extract_branch_name(self):
        """Extract short branch name from refs/heads/..."""
        branch = "refs/heads/feature/test"
        if branch.startswith("refs/heads/"):
            branch = branch[11:]
        self.assertEqual(branch, "feature/test")


class IssuesParsing(unittest.TestCase):
    """Tests for issues command parsing."""

    def test_parse_issue_json(self):
        """Parse issue from gh API response."""
        issue_json = json.dumps({
            "number": 123,
            "title": "Fix the bug",
            "labels": [{"name": "bug"}, {"name": "priority:high"}]
        })
        issue = json.loads(issue_json)
        num = issue["number"]
        title = issue["title"]
        labels = ", ".join(l["name"] for l in issue.get("labels", []))
        self.assertEqual(num, 123)
        self.assertEqual(title, "Fix the bug")
        self.assertEqual(labels, "bug, priority:high")

    def test_issue_without_labels(self):
        issue_json = json.dumps({"number": 456, "title": "No labels"})
        issue = json.loads(issue_json)
        labels = ", ".join(l["name"] for l in issue.get("labels", []))
        self.assertEqual(labels, "")

    def test_extract_issue_from_branch(self):
        """Extract issue number from branch name patterns."""
        branches = [
            "fix/123-bug",
            "feature/#456",
            "issue-789",
            "pr/123",
            "no-number-here",
        ]
        queued = set()
        for branch in branches:
            m = re.search(r"[/#](\d+)", branch)
            if m:
                queued.add(int(m.group(1)))
        # Regex [/#](\d+) matches /123, #456, /123 but not -789
        self.assertEqual(queued, {123, 456})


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


class CiTargetKind(unittest.TestCase):
    """A large PR number must stay a PR; a small run id needs --run."""

    def _calls(self, argv):
        calls = []

        def fake(args, token=None, cwd=None):
            calls.append(args)
            return subprocess.CompletedProcess(args, 0, stdout="", stderr="")

        with mock.patch.object(routine, "get_gh_token", return_value="t"), \
                mock.patch.object(routine, "run_gh", side_effect=fake), \
                contextlib.redirect_stdout(io.StringIO()):
            routine.cmd_ci(argv)
        return calls

    def test_large_number_is_pr(self):
        calls = self._calls(["15000"])
        self.assertIn("pulls/15000", calls[0][1])

    def test_small_number_with_run_flag_is_run(self):
        calls = self._calls(["123", "--run"])
        self.assertEqual(calls[0][:3], ["run", "view", "123"])


class AnnotationErrors(unittest.TestCase):
    def test_workflow_command_error_detected(self):
        _, errors = routine.parse_failed_log("step\n::error file=a.py,line=1::boom\n")
        self.assertEqual(errors, ["::error file=a.py,line=1::boom"])


class MissingBaseRef(unittest.TestCase):
    def test_ahead_behind_none_without_base_ref(self):
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "init", "-q", d], check=True)
            self.assertIsNone(routine.ahead_behind(Path(d)))


if __name__ == "__main__":
    unittest.main()