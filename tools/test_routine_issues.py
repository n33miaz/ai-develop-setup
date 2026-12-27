"""The issues command and the records read from gh."""

import json
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import routine  # noqa: E402
from routine_testkit import SHA, cp, run_cli  # noqa: E402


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


class IssueMarkerWidth(unittest.TestCase):
    def test_marker_survives_the_width_cap(self):
        issue = json.dumps({"number": 5, "title": "t" * 250, "labels": ["type: fix"]})
        _, out, _, _ = run_cli(routine.cmd_issues, [], lambda a: cp(
            issue if "/issues" in a[1] else json.dumps({"number": 1, "ref": "fix/5-a"})))
        self.assertIn("[PR branch: fix/5-a]", out)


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


if __name__ == "__main__":
    unittest.main()
