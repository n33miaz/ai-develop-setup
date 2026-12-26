"""Unit tests for routine check commands (issue #895).

Tests parsing logic with simulated CLI input/output.
"""

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import time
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

    def test_only_documented_branch_names_cover_an_issue(self):
        cases = {
            "feature/12-a": 12, "fix/123-bug": 123, "ci/7": 7, "docs/8-x": 8,
            "feature/2fa-login": None, "release/2026-12": None, "dependabot/npm/7zip-1": None,
            "feature/#456": None, "pr/123": None, "issue-789": None, "user/fix/5-a": None,
        }
        for branch, number in cases.items():
            with self.subTest(branch=branch):
                self.assertEqual(routine.branch_issue_number(branch), number)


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


def cp(stdout="", rc=0, stderr=""):
    return subprocess.CompletedProcess([], rc, stdout=stdout, stderr=stderr)


def run_cli(fn, argv, responder):
    """Run a command with run_gh answered by responder(args); return (rc, stdout, stderr, calls)."""
    calls = []

    def fake(args, token=None, cwd=None):
        calls.append(args)
        return responder(args)

    out, err = io.StringIO(), io.StringIO()
    with mock.patch.object(routine, "get_gh_token", return_value="t"), \
            mock.patch.object(routine, "run_gh", side_effect=fake), \
            contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = fn(argv)
    return rc, out.getvalue(), err.getvalue(), calls


SHA = "7e3214a07c394866d3579213e99e90a70b2d37c3"


def ci_responder(log_rc=0):
    def responder(args):
        if args[:2] == ["run", "view"]:
            return cp("a\n##[error] boom\n", rc=log_rc, stderr="HTTP 404" if log_rc else "")
        if args[1].endswith("/pulls/928"):
            return cp(SHA + "\n")
        checks = [
            {"name": "unit", "id": 11, "url": "https://github.com/o/r/actions/runs/500/job/11", "conclusion": "failure"},
            {"name": "lint", "id": 12, "url": "https://github.com/o/r/actions/runs/500/job/12", "conclusion": "failure"},
            {"name": "e2e", "id": 13, "url": "https://github.com/o/r/actions/runs/600/job/13", "conclusion": "timed_out"},
            {"name": "docs", "id": 14, "url": "https://github.com/o/r/actions/runs/700/job/14", "conclusion": "success"},
        ]
        return cp("\n".join(json.dumps(c) for c in checks))
    return responder


class CiTargetKind(unittest.TestCase):
    """A large PR number must stay a PR; a small run id needs --run."""

    def test_large_number_is_pr(self):
        _, _, _, calls = run_cli(routine.cmd_ci, ["15000"], lambda a: cp())
        self.assertIn("pulls/15000", calls[0][1])

    def test_small_number_with_run_flag_is_run(self):
        _, _, _, calls = run_cli(routine.cmd_ci, ["123", "--run"], lambda a: cp())
        self.assertEqual(calls[0][:3], ["run", "view", "123"])


class CiPullRequest(unittest.TestCase):
    def test_uses_head_sha_and_distinct_run_ids(self):
        rc, out, _, calls = run_cli(routine.cmd_ci, ["928"], ci_responder())
        self.assertEqual(rc, 0)
        self.assertIn(f"commits/{SHA}/check-runs", calls[1][1])
        self.assertIn("--paginate", calls[1])
        views = [c for c in calls if c[:2] == ["run", "view"]]
        self.assertEqual([c[2] for c in views], ["500", "600"])
        for c in views:
            self.assertEqual(c[c.index("--repo") + 1], routine.GITHUB_REPO)
        self.assertIn("unit (id: 11)", out)

    def test_superseded_failure_is_ignored(self):
        old = {"name": "ci-ok", "id": 1, "url": "https://github.com/o/r/actions/runs/10/job/1",
               "conclusion": "failure", "started": "2026-12-20T06:52:26Z"}
        new = {"name": "ci-ok", "id": 2, "url": "https://github.com/o/r/actions/runs/20/job/2",
               "conclusion": "success", "started": "2026-12-20T06:56:06Z"}

        def responder(args):
            if args[1].endswith("/pulls/928"):
                return cp(SHA + "\n")
            return cp("\n".join(json.dumps(c) for c in (old, new)))

        rc, out, _, calls = run_cli(routine.cmd_ci, ["928"], responder)
        self.assertEqual(rc, 0)
        self.assertIn("(none)", out)
        self.assertEqual([c for c in calls if c[:2] == ["run", "view"]], [])

    def test_newer_unstarted_failure_is_reported(self):
        old = {"name": "ci-ok", "id": 100, "url": "https://github.com/o/r/actions/runs/10/job/100",
               "conclusion": "success", "started": "2026-12-20T06:52:26Z"}
        new = {"name": "ci-ok", "id": 200, "url": "https://github.com/o/r/actions/runs/20/job/200",
               "conclusion": "startup_failure", "started": None}

        def responder(args):
            if args[:2] == ["run", "view"]:
                return cp("")
            if args[1].endswith("/pulls/928"):
                return cp(SHA + "\n")
            return cp("\n".join(json.dumps(c) for c in (old, new)))

        _, out, _, _ = run_cli(routine.cmd_ci, ["928"], responder)
        self.assertIn("ci-ok (id: 200)", out)
        self.assertNotIn("(none)", out)

    def test_blocking_conclusions_are_reported(self):
        for conclusion in ("startup_failure", "action_required", "cancelled"):
            with self.subTest(conclusion=conclusion):
                check = {"name": "CI", "id": 1, "url": "https://github.com/o/r/actions/runs/10/job/1",
                         "conclusion": conclusion, "started": "2026-12-20T00:00:00Z"}

                def responder(args, check=check):
                    if args[:2] == ["run", "view"]:
                        return cp("")
                    if args[1].endswith("/pulls/928"):
                        return cp(SHA + "\n")
                    return cp(json.dumps(check))

                _, out, _, calls = run_cli(routine.cmd_ci, ["928"], responder)
                self.assertIn("CI (id: 1)", out)
                self.assertNotIn("(none)", out)
                self.assertEqual([c[2] for c in calls if c[:2] == ["run", "view"]], ["10"])

    def test_log_failure_is_nonzero(self):
        rc, out, _, _ = run_cli(routine.cmd_ci, ["928"], ci_responder(log_rc=1))
        self.assertEqual(rc, 1)
        self.assertIn("Error fetching log", out)

    def test_run_mode_log_failure_is_nonzero(self):
        rc, _, _, calls = run_cli(routine.cmd_ci, ["999", "--run"], lambda a: cp(rc=1, stderr="HTTP 404"))
        self.assertEqual(rc, 1)
        self.assertIn("--repo", calls[0])


class UsageErrors(unittest.TestCase):
    def test_non_numeric_arguments_exit_2(self):
        for fn, argv in ((routine.cmd_threads, ["abc"]), (routine.cmd_ci, ["abc"]), (routine.cmd_ci, ["x", "--run"])):
            with self.subTest(argv=argv), mock.patch.object(routine, "get_gh_token") as tok, \
                    contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as cm:
                    fn(argv)
                self.assertEqual(cm.exception.code, 2)
                tok.assert_not_called()


class ThreadsCommand(unittest.TestCase):
    def test_graphql_paginated_and_formatted(self):
        node = {"path": "a.py", "line": 7, "author": "rev", "title": "High: broken\nmore"}
        rc, out, _, calls = run_cli(routine.cmd_threads, ["928"], lambda a: cp(json.dumps(node) + "\n"))
        self.assertEqual(rc, 0)
        self.assertEqual(calls[0][:2], ["api", "graphql"])
        self.assertIn("--paginate", calls[0])
        self.assertIn("reviewThreads", " ".join(calls[0]))
        self.assertEqual(out.strip(), "a.py:7 [rev] HIGH: High: broken")

    def test_null_line_and_error_exit(self):
        node = {"path": "a.py", "line": None, "author": None, "title": None}
        _, out, _, _ = run_cli(routine.cmd_threads, ["928"], lambda a: cp(json.dumps(node)))
        self.assertIn("a.py:? [?] NONE:", out)
        rc, _, _, _ = run_cli(routine.cmd_threads, ["928"], lambda a: cp(rc=1, stderr="x"))
        self.assertEqual(rc, 1)

    def test_jq_filter_selects_unresolved_only(self):
        self.assertIn("isResolved == false", routine.THREADS_JQ)
        self.assertNotIn(" if ", routine.THREADS_JQ)


class IssuesCommand(unittest.TestCase):
    def _run(self, branches, issues):
        def responder(args):
            if "issues" in args[1]:
                return cp("\n".join(json.dumps(i) for i in issues))
            return cp("\n".join(json.dumps({"number": n, "ref": b, "repo": routine.GITHUB_REPO}) for n, b in enumerate(branches, 1)))
        return run_cli(routine.cmd_issues, [], responder)

    def test_issue_number_matched_as_whole_integer(self):
        issues = [{"number": 12, "title": "a", "labels": []}, {"number": 123, "title": "b", "labels": []}]
        _, out, _, _ = self._run(["fix/123-beta"], issues)
        lines = out.splitlines()
        self.assertNotIn("PR branch", lines[1])
        self.assertIn("PR branch: fix/123-beta", lines[2])

    def test_header_says_queued_work_is_not_included(self):
        for issues in ([], [{"number": 12, "title": "a", "labels": []}]):
            with self.subTest(issues=len(issues)):
                _, out, _, _ = self._run([], issues)
                self.assertIn("queued work is not included", out.splitlines()[0])

    def test_pr_list_failure_is_nonzero(self):
        def responder(args):
            if "issues" in args[1]:
                return cp(json.dumps({"number": 1, "title": "a", "labels": []}))
            return cp(rc=1, stderr="boom")
        rc, _, err, _ = run_cli(routine.cmd_issues, [], responder)
        self.assertEqual(rc, 1)
        self.assertIn("open PRs", err)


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


class Utf8Boundary(unittest.TestCase):
    def test_run_gh_decodes_utf8(self):
        code = "import sys; sys.stdout.buffer.write('revis\\u00e3o'.encode('utf-8'))"
        with mock.patch.object(routine, "GH_CMD", [sys.executable, "-c", code]):
            self.assertEqual(routine.run_gh([]).stdout, "revis\u00e3o")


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


class MissingBaseRef(unittest.TestCase):
    def test_ahead_behind_none_without_base_ref(self):
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "init", "-q", d], check=True)
            self.assertIsNone(routine.ahead_behind(Path(d)))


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


class ThreadTitles(unittest.TestCase):
    def _threads(self, body):
        node = {"path": "a.py", "line": 1, "author": "bot", "title": body}
        _, out, _, _ = run_cli(routine.cmd_threads, ["1"], lambda a: cp(json.dumps(node)))
        return out.strip()

    def test_leading_html_comments_are_skipped(self):
        for body in (
            "<!-- cubic:v=1 -->\n<!-- metadata:{\"confidence\":9} -->\nP1: real title\nmore",
            "<!-- spans\ntwo lines -->\n\nP1: real title",
        ):
            with self.subTest(body=body):
                self.assertEqual(self._threads(body), "a.py:1 [bot] P1: P1: real title")

    def test_priority_labels_are_severities(self):
        for label in ("P0", "P1", "P2", "P3"):
            with self.subTest(label=label):
                self.assertEqual(self._threads(f"{label}: x"), f"a.py:1 [bot] {label}: {label}: x")

    def test_comment_only_body_has_empty_title(self):
        self.assertEqual(self._threads("<!-- only -->"), "a.py:1 [bot] NONE:")

    def test_comment_inside_title_is_kept(self):
        self.assertEqual(self._threads("Low: drop `<!-- x -->`"), "a.py:1 [bot] LOW: Low: drop `<!-- x -->`")


class ThreadSeverity(unittest.TestCase):
    ICON = ('<picture><img src="https://storage.example.com/review-comment-icons-v1/amber-16.svg" width="16" '
            'height="16" align="absmiddle" alt=""></picture>')

    def _threads(self, body):
        node = {"path": "a.py", "line": 1, "author": "bot", "title": body}
        _, out, _, _ = run_cli(routine.cmd_threads, ["1"], lambda a: cp(json.dumps(node)))
        return out.strip()

    def test_label_line_gives_the_severity_and_the_next_bold_line_the_title(self):
        for label in ("Critical", "Major", "Minor", "Trivial"):
            for note in ("", "<!-- reachability -->\n\n"):
                with self.subTest(label=label, note=note):
                    body = (f"<!-- generated:v1 -->\n\n**{self.ICON} {label}** · **Functional Correctness** · "
                            f"**Low value**\n\n{note}**Use the `send` date, not the start date.**\n\n"
                            "If the command starts before midnight, **it repeats**.\n")
                    self.assertEqual(self._threads(body),
                                     f"a.py:1 [bot] {label.upper()}: Use the `send` date, not the start date.")

    def test_label_forms_are_severities(self):
        for headline, severity in (
            ("_\U0001f534 Critical_", "CRITICAL"),
            ("_\u26a0\ufe0f Potential issue_ | _\U0001f7e0 Major_", "MAJOR"),
            ("[High] broken", "HIGH"),
            ("**Medium** broken", "MEDIUM"),
            ("Severity: low", "LOW"),
            ("High severity: broken", "HIGH"),
            ("nit - rename", "NIT"),
            ("**<sub><sub>![P1 Badge](https://example.com/P1)</sub></sub> broken**", "P1"),
        ):
            with self.subTest(headline=headline):
                self.assertIn(f"] {severity}: ", self._threads(headline))

    def test_severity_words_in_prose_are_not_labels(self):
        for title in ("Allow low latency mode", "Critical section is never released", "low-latency mode breaks",
                      "Return info about `high` load"):
            with self.subTest(title=title):
                self.assertEqual(self._threads(title), f"a.py:1 [bot] NONE: {title}")

    def test_separator_inside_a_title_does_not_replace_it(self):
        self.assertEqual(self._threads("P2: `a | b` fails\n\n**Suggested fix**"), "a.py:1 [bot] P2: P2: `a | b` fails")

    def test_titles_keep_code_and_type_parameters(self):
        for title in ("P2: `<img>` needs a label", "P2: return Vec<T> here"):
            with self.subTest(title=title):
                self.assertEqual(self._threads(title), f"a.py:1 [bot] P2: {title}")


class ThreadsOfSeveralPrs(unittest.TestCase):
    def test_each_line_names_its_pr(self):
        node = {"path": "a.py", "line": 1, "author": "bot", "title": "High: x"}
        _, out, _, _ = run_cli(routine.cmd_threads, ["1", "o/r#2"], lambda a: cp(json.dumps(node)))
        self.assertEqual(out.splitlines(), [
            f"{routine.GITHUB_REPO}#1 a.py:1 [bot] HIGH: High: x",
            "o/r#2 a.py:1 [bot] HIGH: High: x",
        ])


class JsonLineRecords(unittest.TestCase):
    """gh --jq leaves U+0085 and U+2028 unescaped, so only a line feed separates records."""

    @staticmethod
    def _raw(record):
        return cp(json.dumps(record, ensure_ascii=False) + "\n")

    def _ci(self, checks):
        def responder(args):
            if args[:2] == ["run", "view"]:
                return cp("")
            return cp(SHA) if args[1].endswith("/pulls/1") else checks
        return run_cli(routine.main, ["ci", "1"], responder)

    def _issues(self, issues, prs):
        return run_cli(routine.main, ["issues"], lambda a: issues if "/issues" in a[1] else prs)

    def test_thread_with_unicode_line_break_is_listed(self):
        for char in ("\u0085", "\u2028"):
            with self.subTest(char=ascii(char)):
                node = {"path": "a.py", "line": 1, "author": "bot", "title": f"High: bug{char}more"}
                _, out, _, _ = run_cli(routine.main, ["threads", "1"], lambda a: self._raw(node))
                self.assertEqual(out.strip(), "a.py:1 [bot] HIGH: High: bug")

    def test_check_with_unicode_line_break_is_listed(self):
        _, out, _, _ = self._ci(self._raw({"name": "unit\u0085x", "id": 7, "url": "", "conclusion": "failure"}))
        self.assertIn("(id: 7)", out)

    def test_issue_and_branch_with_unicode_line_break_are_listed(self):
        issue = self._raw({"number": 5, "title": "one\u0085two", "labels": []})
        _, out, _, _ = self._issues(issue, self._raw({"number": 1, "ref": "fix/5-a\u0085b"}))
        self.assertIn("one two ()", out)
        self.assertIn("PR branch: fix/5-a", out)

    def test_unreadable_record_is_an_error(self):
        good_issue = cp('{"number": 5, "title": "a", "labels": []}')
        runs = {
            "threads": lambda bad: run_cli(routine.main, ["threads", "1"], lambda a: bad),
            "checks": self._ci,
            "issues": lambda bad: self._issues(bad, cp("")),
            "open prs": lambda bad: self._issues(good_issue, bad),
        }
        for name, run in runs.items():
            for bad in ('{"path": "a', "[]"):
                with self.subTest(source=name, bad=bad):
                    rc, out, err, _ = run(cp(bad))
                    self.assertEqual(rc, 1)
                    self.assertEqual(out, "")
                    self.assertIn("unreadable record", err)

    def test_open_pr_without_branch_is_an_error(self):
        with mock.patch.object(routine, "run_gh", return_value=cp('{"number": 1}')):
            prs, error = routine.fetch_open_prs("t")
        self.assertEqual(prs, [])
        self.assertIn("unreadable record", error)


class CheckIdentity(unittest.TestCase):
    RUNS = [{"id": 10, "workflow": 1, "name": "CI", "conclusion": "success"},
            {"id": 20, "workflow": 2, "name": "Nightly", "conclusion": "success"},
            {"id": 30, "workflow": 1, "name": "CI", "conclusion": "success"}]

    def _ci(self, *checks):
        def responder(args):
            if args[:2] == ["run", "view"]:
                return cp("")
            if args[1].endswith("/pulls/1"):
                return cp(SHA)
            rows = checks if "/check-runs" in args[1] else self.RUNS if "head_sha=" in args[1] else []
            return cp("\n".join(json.dumps(row) for row in rows))
        return run_cli(routine.cmd_ci, ["1"], responder)[1]

    @staticmethod
    def _check(check_id, run_id, conclusion, name="unit", app="github-actions"):
        url = f"https://github.com/o/r/actions/runs/{run_id}/job/{check_id}" if run_id else "https://example.com"
        return {"name": name, "id": check_id, "url": url, "app": app, "conclusion": conclusion}

    def test_pending_checks_are_counted(self):
        out = self._ci(self._check(1, 10, None), self._check(2, 10, None, "lint"), self._check(3, 10, "success", "docs"))
        self.assertIn("Pending checks: 2", out)
        self.assertIn("Pending checks: 0", self._ci(self._check(1, 10, "success")))

    def test_pending_rerun_replaces_the_old_result(self):
        out = self._ci(self._check(1, 10, "failure"), self._check(2, 30, None))
        self.assertIn("Pending checks: 1", out)
        self.assertIn("(none)", out)

    def test_same_name_in_two_workflows_is_two_checks(self):
        out = self._ci(self._check(1, 10, "failure"), self._check(2, 20, "success"))
        self.assertIn("CI / unit (id: 1)", out)

    def test_check_without_a_run_is_named_by_its_app(self):
        out = self._ci(self._check(1, None, "failure", app="reviewer"), self._check(2, 10, "success"))
        self.assertIn("reviewer / unit (id: 1)", out)


class RunsWithoutChecks(unittest.TestCase):
    """A run that is blocked, failed at startup or queued has no check run to show for it."""

    @staticmethod
    def _run(run_id, conclusion, status="completed", workflow=1, event="pull_request"):
        return {"id": run_id, "workflow": workflow, "name": "CI", "event": event, "status": status,
                "conclusion": conclusion}

    @staticmethod
    def _check(check_id, run_id, conclusion, name="unit"):
        return {"name": name, "id": check_id, "url": f"https://github.com/o/r/actions/runs/{run_id}/job/{check_id}",
                "app": "github-actions", "conclusion": conclusion}

    def _ci(self, runs, checks=()):
        def responder(args):
            if args[1].endswith("/pulls/1"):
                return cp(SHA)
            rows = checks if "/check-runs" in args[1] else runs if "head_sha=" in args[1] else []
            return cp("\n".join(json.dumps(row) for row in rows))
        rc, out, _, calls = run_cli(routine.cmd_ci, ["1"], responder)
        self.assertEqual(rc, 0)
        return out, [c[2] for c in calls if c[:2] == ["run", "view"]]

    def test_run_state_is_requested(self):
        _, _, _, calls = run_cli(routine.cmd_ci, ["1"], lambda a: cp(SHA if a[1].endswith("/pulls/1") else ""))
        query = next(c for c in calls if "head_sha=" in c[1])[-1]
        for field in (".event", ".status", ".conclusion"):
            self.assertIn(field, query)

    def test_blocked_run_is_reported_without_asking_for_its_log(self):
        for conclusion in ("action_required", "startup_failure", "failure", "cancelled"):
            with self.subTest(conclusion=conclusion):
                out, logs = self._ci([self._run(10, conclusion)])
                self.assertIn(f"CI (run: 10, {conclusion})", out)
                self.assertNotIn("(none)", out)
                self.assertEqual(logs, [])

    def test_unfinished_run_is_pending(self):
        for status in ("queued", "waiting", "in_progress"):
            for checks in ([], [self._check(1, 10, "success")]):
                with self.subTest(status=status, checks=len(checks)):
                    out, _ = self._ci([self._run(10, None, status)], checks)
                    self.assertIn("Pending checks: 1", out)
                    self.assertIn(f"CI (run: 10, {status})", out)
                    self.assertIn("(none)", out)

    def test_success_of_another_event_does_not_hide_a_blocked_run(self):
        for blocked, passed in ((30, 20), (20, 30)):
            with self.subTest(blocked=blocked):
                out, _ = self._ci([self._run(blocked, "action_required"),
                                   self._run(passed, "success", event="workflow_dispatch")],
                                  [self._check(1, passed, "success")])
                self.assertIn(f"CI (run: {blocked}, action_required)", out)

    def test_success_of_another_event_keeps_the_check_of_each_event(self):
        for conclusion, pending, failed in (("failure", 0, "CI / unit (id: 1)"), (None, 1, "(none)")):
            with self.subTest(conclusion=conclusion):
                status = "completed" if conclusion else "in_progress"
                out, logs = self._ci([self._run(10, conclusion, status),
                                      self._run(20, "success", event="workflow_dispatch")],
                                     [self._check(1, 10, conclusion), self._check(2, 20, "success")])
                self.assertIn(f"Pending checks: {pending}", out)
                self.assertIn(failed, out)
                self.assertEqual(logs, ["10"] if conclusion else [])

    def test_unfinished_run_stays_pending_when_an_older_rerun_replaces_its_check(self):
        out, _ = self._ci([self._run(10, "success"), self._run(20, None, "in_progress")],
                          [self._check(2, 20, None), self._check(3, 10, "success")])
        self.assertIn("Pending checks: 1", out)
        self.assertIn("CI (run: 20, in_progress)", out)

    def test_run_replaced_by_a_newer_one_is_ignored(self):
        for conclusion, status in (("cancelled", "completed"), (None, "queued")):
            with self.subTest(conclusion=conclusion):
                out, _ = self._ci([self._run(10, conclusion, status), self._run(30, "success")],
                                  [self._check(1, 30, "success")])
                self.assertIn("Pending checks: 0", out)
                self.assertIn("(none)", out)

    def test_checks_of_a_replaced_run_are_ignored_while_the_newer_one_runs(self):
        old = [self._check(1, 10, "cancelled"), self._check(2, 10, "cancelled", "late")]
        for newer in ([], [self._check(5, 20, None)]):
            with self.subTest(newer=len(newer)):
                out, logs = self._ci([self._run(10, "cancelled"), self._run(20, None, "in_progress")], old + newer)
                self.assertIn("Pending checks: 1", out)
                self.assertIn("(none)", out)
                self.assertEqual(logs, [])

    def test_failure_of_an_older_run_repeated_later_is_kept(self):
        out, logs = self._ci([self._run(10, "failure"), self._run(20, None, "in_progress")],
                             [self._check(2, 20, None), self._check(3, 10, "failure")])
        self.assertIn("CI / unit (id: 3)", out)
        self.assertEqual(logs, ["10"])

    def test_run_explained_by_its_checks_is_not_repeated(self):
        out, logs = self._ci([self._run(10, "failure")], [self._check(1, 10, "failure")])
        self.assertNotIn("(run: 10", out)
        self.assertEqual(logs, ["10"])
        out, _ = self._ci([self._run(10, None, "in_progress")], [self._check(1, 10, None)])
        self.assertIn("Pending checks: 1", out)
        self.assertNotIn("(run: 10", out)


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


class RunnerCleanupSteps(unittest.TestCase):
    STEPS = ["Set up job", "Checkout", "Post results", "Post Checkout", "Post deploy", "deploy", "Cleanup"]

    def _errors(self, step, before=""):
        def responder(args):
            if args[:2] == ["run", "view"]:
                return cp(f"{before}job\t{step}\t##[error]boom\n")
            return cp(json.dumps({"name": "job", "steps": self.STEPS}))
        return run_cli(routine.cmd_ci, ["5", "--run"], responder)[1].count("##[error]boom")

    def test_post_step_of_an_earlier_step_is_skipped(self):
        self.assertEqual(self._errors("Post Checkout", "job\tdeploy\t##[error]real\n"), 0)

    def test_steps_the_runner_did_not_create_are_kept(self):
        for step in ("Post results", "Post deploy", "Cleanup", "UNKNOWN STEP"):
            with self.subTest(step=step):
                self.assertEqual(self._errors(step), 1)

    def test_group_never_hides_an_error(self):
        for group in ("Cleanup", "Post Checkout"):
            for step in ("Checkout", "deploy"):
                with self.subTest(group=group, step=step):
                    self.assertEqual(self._errors(step, f"job\tCheckout\t##[group]{group}\n"), 1)

    def test_unavailable_job_list_is_nonzero(self):
        rc, out, _, _ = run_cli(routine.cmd_ci, ["5", "--run"],
                                lambda a: cp("") if a[0] == "run" else cp(rc=1, stderr="HTTP 500"))
        self.assertEqual(rc, 1)
        self.assertIn("HTTP 500", out)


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


class CommitStatuses(unittest.TestCase):
    """A result published as a commit status has no check run."""

    def _ci(self, *statuses, rc=0):
        def responder(args):
            if args[1].endswith("/pulls/1"):
                return cp(SHA)
            if f"/commits/{SHA}/status" in args[1]:
                return cp("\n".join(json.dumps(row) for row in statuses), rc=rc, stderr="HTTP 500" if rc else "")
            return cp("")
        return run_cli(routine.cmd_ci, ["1"], responder)

    def test_failed_status_is_reported(self):
        for state in ("failure", "error"):
            with self.subTest(state=state):
                _, out, _, _ = self._ci({"context": "ci-ok", "state": state})
                self.assertIn(f"ci-ok (status: {state})", out)
                self.assertNotIn("(none)", out)

    def test_pending_status_is_counted(self):
        _, out, _, _ = self._ci({"context": "ci-ok", "state": "pending"}, {"context": "docs", "state": "success"})
        self.assertIn("Pending checks: 1", out)
        self.assertIn("ci-ok (status: pending)", out)
        self.assertNotIn("docs", out)
        self.assertIn("(none)", out)

    def test_unavailable_statuses_are_an_error(self):
        rc, _, err, _ = self._ci(rc=1)
        self.assertEqual(rc, 1)
        self.assertIn("HTTP 500", err)


class CleanupOnlyFailure(unittest.TestCase):
    def test_job_that_failed_only_in_cleanup_keeps_its_errors(self):
        cleanup = {"a\tPost Cache", "b\tPost Cache"}
        log = ("a\tBuild\t##[error]real\na\tPost Cache\t##[error]noise\n"
               "b\tPost Cache\t##[error]cache upload failed\n")
        self.assertEqual(routine.parse_failed_log(log, cleanup)[1],
                         ["a\tBuild\t##[error]real", "b\tPost Cache\t##[error]cache upload failed"])


class IssueMarkerWidth(unittest.TestCase):
    def test_marker_survives_the_width_cap(self):
        issue = json.dumps({"number": 5, "title": "t" * 250, "labels": ["type: fix"]})
        _, out, _, _ = run_cli(routine.cmd_issues, [], lambda a: cp(
            issue if "/issues" in a[1] else json.dumps({"number": 1, "ref": "fix/5-a"})))
        self.assertIn("[PR branch: fix/5-a]", out)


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


class HeadlineTime(unittest.TestCase):
    def test_long_line_of_separators_is_matched_quickly(self):
        start = time.perf_counter()
        routine.comment_headline("|" * 16000 + "x")
        self.assertLess(time.perf_counter() - start, 2.0)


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


TOKEN = "token-that-must-not-be-printed"
COMMANDS = (["threads", "1"], ["ci", "1"], ["lanes"], ["issues"], ["orient", "."])


def fake_cli(cmd, env=None, cwd=None):
    """Answer every gh and git call with output far over both caps."""
    long = "x" * 300

    def rows(make):
        return cp("\n".join(json.dumps(make(i)) for i in range(1, 101)))

    if cmd[0] == "git":
        if "worktree" in cmd:
            return cp("".join(f"worktree /w/{long}{i}\nHEAD abc12345\nbranch refs/heads/b{i}\n\n" for i in range(100)))
        if "diff" in cmd:
            return cp(f" {long} | 1 +\n" * 100)
        if "--show-current" in cmd:
            return cp("")
        if "rev-list" in cmd:
            return cp("1\t2\n")
        return cp(f"1700000000 {long}\n")
    if cmd[1:3] == ["auth", "token"]:
        return cp(TOKEN + "\n")
    if cmd[1:3] == ["run", "view"]:
        return cp(f"##[error]{long}\n" * 100)
    url = cmd[2]
    if url == "graphql":
        return rows(lambda i: {"path": "a.py", "line": i, "author": "bot", "title": long})
    if url.endswith("/pulls/1"):
        return cp(SHA)
    if "/check-runs" in url:
        return rows(lambda i: {"name": f"{long}{i}", "id": i, "app": "a", "conclusion": "failure",
                               "url": f"https://github.com/o/r/actions/runs/5/job/{i}"})
    if "/issues" in url:
        return rows(lambda i: {"number": i, "title": long, "labels": []})
    return cp("")


def run_main(argv, fake):
    """Run main() with only the process boundary simulated; return (rc, stdout, stderr)."""
    out, err = io.StringIO(), io.StringIO()
    with mock.patch.object(routine, "_run", side_effect=fake), \
            contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = routine.main(argv)
    return rc, out.getvalue(), err.getvalue()


class OutputCaps(unittest.TestCase):
    def _assert_capped(self, text, lines, width):
        rows = text.rstrip("\n").split("\n")
        self.assertEqual(len(rows), lines)
        self.assertEqual(max(map(len, rows)), width)

    def test_every_command_is_capped_by_default(self):
        for argv in COMMANDS:
            with self.subTest(command=argv[0]):
                rc, out, _ = run_main(argv, fake_cli)
                self.assertEqual(rc, 0)
                self._assert_capped(out, 40, 200)

    def test_every_command_takes_both_caps(self):
        for argv in COMMANDS:
            with self.subTest(command=argv[0]):
                _, out, _ = run_main(argv + ["--lines", "8", "--width", "30"], fake_cli)
                self._assert_capped(out, 8, 30)

    def test_error_messages_are_capped(self):
        noise = ("e" * 300 + "\n") * 100
        failures = [(argv, lambda cmd: cmd[1:3] != ["auth", "token"]) for argv in COMMANDS]
        failures += [
            (["threads", "1"], lambda cmd: cmd[1:3] == ["auth", "token"]),
            (["ci", "1"], lambda cmd: "--paginate" in cmd),
            (["lanes"], lambda cmd: cmd[0] == "gh" and "api" in cmd),
            (["issues"], lambda cmd: "state=open" in " ".join(cmd)),
            (["orient", "."], lambda cmd: "log" in cmd or "rev-parse" in cmd and "--verify" not in cmd),
            (["orient", "."], lambda cmd: "diff" in cmd),
        ]
        for number, (argv, fails) in enumerate(failures):
            def fake(cmd, env=None, cwd=None, fails=fails):
                return cp(rc=1, stderr=noise) if fails(cmd) else fake_cli(cmd)

            for caps, lines, width in (([], 40, 200), (["--lines", "3", "--width", "30"], 3, 30)):
                with self.subTest(case=number, command=argv[0], lines=lines):
                    rc, _, err = run_main(argv + caps, fake)
                    self.assertEqual(rc, 1)
                    # main() reports a failed token request and only knows the default caps.
                    if number == len(COMMANDS):
                        self._assert_capped(err, 40, 200)
                    else:
                        self._assert_capped(err, lines, width)


class ReadOnlyByConstruction(unittest.TestCase):
    GIT_READS = (["worktree", "list"], ["status"], ["log"], ["rev-list"], ["branch", "--show-current"],
                 ["rev-parse"], ["merge-base"], ["diff"])

    def _assert_read_only(self, cmd):
        if cmd[0] == "git":
            args = cmd[2:] if cmd[1] == "--no-optional-locks" else self.fail(f"git may take locks: {cmd}")
            args = args[2:] if args[0] == "-C" else args
            self.assertTrue(any(args[:len(read)] == read for read in self.GIT_READS), cmd)
            return
        self.assertEqual(cmd[0], "gh")
        if cmd[1:] == ["auth", "token"] or cmd[1:3] == ["run", "view"]:
            return
        self.assertEqual(cmd[1], "api", cmd)
        self.assertFalse({"-X", "--method", "--input", "--field", "--raw-field"} & set(cmd), cmd)
        if cmd[2] == "graphql":
            query = next(arg for arg in cmd if arg.startswith("query="))
            self.assertTrue(query.startswith("query=query("), query)
            self.assertNotIn("mutation", query)
        else:
            # A field would turn a REST request into a POST.
            self.assertFalse({"-f", "-F"} & set(cmd), cmd)

    def test_commands_only_read_and_never_print_the_token(self):
        seen = []

        def fake(cmd, env=None, cwd=None):
            seen.append(cmd)
            return fake_cli(cmd)

        for argv in (*COMMANDS, ["ci", "5", "--run"]):
            with self.subTest(command=argv):
                seen.clear()
                _, out, err = run_main(argv, fake)
                self.assertTrue(seen)
                for cmd in seen:
                    self._assert_read_only(cmd)
                self.assertNotIn(TOKEN, out + err)


if __name__ == "__main__":
    unittest.main()
