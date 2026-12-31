"""Tests for tools/prior_work.py."""

import contextlib
import io
import itertools
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import prior_work
import routine
from routine_testkit import cp

PARAMS = prior_work.load_params()
REPO = "owner/name"
SUBJECT = "Check for earlier work before a task"


def query(subject=SUBJECT, issue=7, branch=None, areas=()):
    return {"subject": subject, "issue": issue, "branch": branch, "areas": list(areas), "repo": REPO}


def pr(state="open", branch="feature/7-thing", title="Other title", body="", number=20, files=(), head="abc",
       base="develop"):
    return {"state": state, "number": number, "title": title, "body": body, "url": f"https://example.test/{number}",
            "headRefName": branch, "headRefOid": head, "baseRefName": base, "isCrossRepository": False,
            "files": [{"path": path} for path in files], "closingIssuesReferences": []}


def issue(state="OPEN", reason=""):
    return {"state": state, "stateReason": reason, "title": "The issue", "url": "https://example.test/i/7"}


def worktree(branch="feature/7-thing", files=("tools/a.py",), unpushed=0, head="def"):
    return {"path": "wt/seven", "branch": branch, "head": head, "files": list(files), "unpushed": unpushed}


def judge(facts, **kwargs):
    return prior_work.judge(query(**kwargs), facts, PARAMS)


class VerdictTest(unittest.TestCase):
    CASES = {
        "in_progress": {"queue": [{"issue": 7, "state": "running"}]},
        "half_ready": {"worktrees": [worktree()]},
        "already_done": {"issue": issue("CLOSED", "COMPLETED")},
    }

    def test_each_verdict_and_exit_code(self):
        for verdict, facts in self.CASES.items():
            with self.subTest(verdict):
                self.assertEqual(judge(facts)["verdict"], verdict)
                self.assertEqual(judge(facts)["exit"], prior_work.EXIT_CODES[verdict])
        self.assertEqual((judge({})["verdict"], judge({})["exit"]), ("new", 0))

    def test_precedence_of_each_pair(self):
        for first, second in itertools.combinations(self.CASES, 2):
            with self.subTest(f"{first} over {second}"):
                self.assertEqual(judge({**self.CASES[second], **self.CASES[first]})["verdict"], first)
        for verdict, facts in self.CASES.items():
            with self.subTest(f"{verdict} over unknown"):
                self.assertEqual(judge({**facts, "unknown": [("branches", "x")]})["verdict"], verdict)

    def test_open_pr_and_queued_item_with_the_same_subject_are_in_progress(self):
        self.assertEqual(judge({"prs": [pr()]})["verdict"], "in_progress")
        same = {"queue": [{"subject": "check for EARLIER work before the task", "state": "queued"}]}
        self.assertEqual(judge(same, issue=None)["verdict"], "in_progress")

    def test_finished_queue_item_and_records_are_only_related(self):
        for facts in ({"queue": [{"issue": 7, "state": "done"}]}, {"records": [{"issue": 7, "state": "queued"}]}):
            result = judge(facts)
            self.assertEqual((result["verdict"], result["evidence"][0]["level"]), ("new", "related"))

    def test_half_ready_from_unpushed_branch_and_closed_pr(self):
        for facts in ({"worktrees": [worktree(files=(), unpushed=2)]},
                      {"branches": [("feature/7-thing", "def")]},
                      {"prs": [pr("closed")]}):
            with self.subTest(facts=list(facts)):
                self.assertEqual(judge(facts)["verdict"], "half_ready")

    def test_merged_work_is_not_half_ready(self):
        merged = pr("merged", head="def")
        facts = {"prs": [merged, pr("closed", number=19)], "branches": [("feature/7-thing", "def")],
                 "worktrees": [worktree(files=(), unpushed=3)]}
        self.assertEqual(judge(facts)["verdict"], "new")

    def test_refs_keeps_an_umbrella_issue_new_and_closes_finishes_it(self):
        for body in ("Refs #7", "Part of #7"):
            result = judge({"issue": issue(), "prs": [pr("merged", body=body)]})
            self.assertEqual(result["verdict"], "new", body)
        for body in ("Closes #7", "fixes owner/name#7"):
            self.assertEqual(judge({"issue": issue(), "prs": [pr("merged", body=body)]})["verdict"], "already_done")

    def test_closing_keyword_does_not_count_when_quoted_reopened_or_off_base(self):
        for facts in ({"prs": [pr("merged", body="`Closes #7` <!-- Closes #7 -->")]},
                      {"issue": issue("OPEN", "REOPENED"), "prs": [pr("merged", body="Closes #7")]},
                      {"prs": [pr("merged", body="Closes #7", base="feature/1-stack")]},
                      {"prs": [pr("merged", body="Closes #71, closes other/repo#7")]}):
            self.assertEqual(judge(facts)["verdict"], "new", facts)

    def test_merged_same_title_needs_overlapping_files(self):
        facts = {"prs": [pr("merged", branch="x", title=f"feat(tools): {SUBJECT}", files=["tools/a.py"])]}
        self.assertEqual(judge(facts, issue=None)["verdict"], "new")
        self.assertEqual(judge(facts, issue=None, areas=["ui/*"])["verdict"], "new")
        self.assertEqual(judge(facts, issue=None, areas=["tools/*.py"])["verdict"], "already_done")

    def test_not_planned_is_refused_with_its_reason(self):
        result = judge({"issue": issue("CLOSED", "NOT_PLANNED")})
        self.assertEqual((result["verdict"], result["refused"], result["exit"]), ("already_done", True, 10))
        self.assertIn("closed as not planned", result["evidence"][0]["text"])

    def test_word_overlap_and_area_are_only_related(self):
        facts = {"prs": [pr(branch="x", title="Check earlier work for reports", files=["tools/a.py"])],
                 "branches": [("feature/9-check-earlier-work-reports", "1")],
                 "worktrees": [worktree(branch="other")]}
        result = judge(facts, issue=None, areas=["tools"])
        self.assertEqual(result["verdict"], "new")
        self.assertEqual([entry["level"] for entry in result["evidence"]], ["related"] * 3)

    def test_issue_number_is_a_whole_leading_segment(self):
        for name in ("feature/17-x", "17-x", "release/1.7.0", "v7", "fix/bump-to-7", "feature/70-x"):
            self.assertFalse(prior_work.branch_names_issue(name, 7), name)
        for name in ("backup/2026-12-01", "2026-12", "notes/2026_12_31-x"):
            self.assertFalse(prior_work.branch_names_issue(name, 2026), name)
        for name in ("7-x", "feature/7-x", "ci/7", "7_x"):
            self.assertTrue(prior_work.branch_names_issue(name, 7), name)

    def test_renamed_subject_is_found_by_issue_and_branch_name(self):
        facts = {"branches": [("7-old-name", "1")]}
        self.assertEqual(judge(facts, subject="Something renamed entirely")["verdict"], "half_ready")

    def test_unknown_source_never_reads_as_plain_new(self):
        result = judge({"unknown": [("issue", "boom")]})
        self.assertEqual((result["verdict"], result["exit"]), ("new (incomplete)", 2))

    def test_render_caps_evidence_and_keeps_unknown(self):
        facts = {"records": [{"issue": 7, "note": f"n{i}\nx"} for i in range(15)], "unknown": [("queue", "bad")]}
        lines = prior_work.render(judge(facts), PARAMS).split("\n")
        self.assertEqual(len(lines), 1 + 10 + 1 + 1)
        self.assertEqual(lines[-2:], ["  ... (5 more)", "  unknown: queue: bad"])


class CommandTest(unittest.TestCase):
    """The command against a temporary repository, with gh replaced."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.root = self.folder / "repo"
        self.root.mkdir()
        self.git("init", "-b", "develop")
        (self.root / "a.txt").write_text("one\n", encoding="utf-8")
        self.git("add", "a.txt")
        self.git("-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-m", "start")
        self.git("update-ref", "refs/remotes/origin/develop", "HEAD")

    def git(self, *args):
        return subprocess.run(["git", "-C", str(self.root), *args], check=True, capture_output=True).stdout

    def run_check(self, *argv, gh=None):
        answers = gh or (lambda args: cp(json.dumps(issue()) if args[0] == "issue" else "[]"))
        out = io.StringIO()
        with mock.patch.object(routine, "get_gh_token", return_value="t"), \
                mock.patch.object(routine, "run_gh", side_effect=lambda args, token=None, cwd=None: answers(args)), \
                contextlib.redirect_stdout(out):
            rc = prior_work.main(["check", "--subject", SUBJECT, "--json", *argv], root=self.root)
        return rc, json.loads(out.getvalue())

    def test_clean_repository_is_new(self):
        rc, result = self.run_check("--issue", "7")
        self.assertEqual((rc, result["verdict"], result["unknown"]), (0, "new", []))

    def test_dirty_worktree_is_half_ready_and_nothing_is_written(self):
        tree = self.folder / "seven"
        self.git("worktree", "add", "-b", "feature/7-thing", str(tree))
        (tree / "a.txt").write_text("two\n", encoding="utf-8")
        (tree / "new.txt").write_text("x\n", encoding="utf-8")

        def snapshot():
            files = {str(p): p.stat().st_mtime_ns for p in self.folder.rglob("*") if p.is_file()}
            return files, subprocess.run(["git", "--no-optional-locks", "-C", str(tree), "status", "--porcelain"],
                                         check=True, capture_output=True).stdout

        before = snapshot()
        rc, result = self.run_check("--issue", "7")
        self.assertEqual(snapshot(), before)
        self.assertEqual((rc, result["verdict"]), (12, "half_ready"))
        self.assertIn("seven on feature/7-thing: 2 uncommitted files, 0 unpushed", result["evidence"][0]["text"])

    def test_unmerged_local_and_remote_branch_is_listed_once(self):
        self.git("checkout", "-b", "fix/7-thing")
        self.git("-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "--allow-empty", "-m", "more")
        self.git("update-ref", "refs/remotes/origin/fix/7-thing", "HEAD")
        self.git("checkout", "develop")
        rc, result = self.run_check("--issue", "7")
        self.assertEqual(rc, 12)
        self.assertEqual([e["level"] for e in result["evidence"]], ["half_ready", "related"])

    def test_failing_gh_is_incomplete(self):
        rc, result = self.run_check("--issue", "7", gh=lambda args: cp(rc=1, stderr="HTTP 502"))
        self.assertEqual((rc, result["verdict"]), (2, "new (incomplete)"))
        self.assertEqual([u["source"] for u in result["unknown"]], ["issue", "pull_requests"])

    def test_pull_request_limit_is_incomplete(self):
        full = json.dumps([pr(branch="x", number=n) for n in range(PARAMS["limits"]["pull_requests"])])
        rc, result = self.run_check(gh=lambda args: cp(full))
        self.assertEqual((rc, result["unknown"][0]["source"]), (2, "pull_requests"))

    def test_optional_files_are_read_and_a_bad_one_is_unknown(self):
        queue = self.folder / "queue.json"
        queue.write_text(json.dumps([{"subject": SUBJECT, "state": "queued"}]), encoding="utf-8")
        records = self.folder / "records.json"
        records.write_text('{"items": []}', encoding="utf-8")
        reports = self.folder / "reports"
        reports.mkdir()
        (reports / "notes.md").write_text(f"# {SUBJECT}\nbody\n", encoding="utf-8")
        rc, result = self.run_check("--queue", str(queue), "--records", str(records), "--reports", str(reports))
        self.assertEqual((rc, result["verdict"]), (11, "in_progress"))
        self.assertEqual([u["source"] for u in result["unknown"]], ["records"])
        self.assertIn("notes.md", result["evidence"][-1]["text"])

    def test_source_that_is_off_is_not_read(self):
        params = prior_work.load_params()
        params["sources"].update(issue=False, pull_requests=False)
        with mock.patch.object(prior_work, "load_params", return_value=params):
            rc, _ = self.run_check("--issue", "7", gh=lambda args: self.fail("gh was called"))
        self.assertEqual(rc, 0)

    def test_unexpected_failure_exits_2(self):
        with mock.patch.object(prior_work, "judge", side_effect=KeyError("x")), \
                contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(prior_work.main(["check", "--subject", "s"], root=self.root), 2)


if __name__ == "__main__":
    unittest.main()
