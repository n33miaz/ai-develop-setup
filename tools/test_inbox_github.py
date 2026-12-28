"""GitHub conditions, against a fake `gh` run as a real child process."""

import contextlib
import io
import json
import sys
import unittest

import inbox
from inbox_testkit import InboxCase

FAKE = """
import json, pathlib, sys, time
folder = pathlib.Path(sys.argv[1])
with open(folder / "calls", "a", encoding="utf-8") as fh:
    fh.write(json.dumps(sys.argv[2:]) + "\\n")
answer = json.loads((folder / "answer.json").read_text(encoding="utf-8"))
time.sleep(answer.get("sleep", 0))
sys.stderr.write(answer.get("stderr", ""))
sys.stdout.write(answer.get("stdout", ""))
sys.exit(answer.get("code", 0))
"""


class GitHubChecks(InboxCase):
    def setUp(self):
        super().setUp()
        script = self.folder / "fake_gh.py"
        script.write_text(FAKE, encoding="utf-8")
        self.config["check"]["gh_command"] = [sys.executable, str(script), str(self.folder)]

    def answer(self, body=None, **kwargs):
        if body is not None:
            kwargs["stdout"] = json.dumps(body)
        (self.folder / "answer.json").write_text(json.dumps(kwargs), encoding="utf-8")

    def calls(self):
        path = self.folder / "calls"
        return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()] if path.exists() else []

    def assert_left_open(self, reason):
        closed, warnings, failed = inbox.run_checks(self.config)
        self.assertEqual((closed, failed), ([], 1))
        self.assertIn("check of item 1 failed: ", warnings[0])
        self.assertIn(reason, warnings[0])
        self.assertEqual(self.states(), {"wait": "open"})

    def test_merged_pull_request_closes_the_item(self):
        self.add("wait", github=("pr_merged", "octo/repo.name#12"))
        self.answer({"number": 12, "merged": False, "state": "closed"})
        self.assertEqual(inbox.run_checks(self.config), ([], [], 0))
        self.answer({"number": 12, "merged": True})
        self.assertEqual(inbox.run_checks(self.config), ([1], [], 0))
        expected = ["api", "--method", "GET", "--hostname", "github.com", "repos/octo/repo.name/pulls/12"]
        self.assertEqual(self.calls(), [expected, expected])

    def test_closed_issue_closes_the_item(self):
        self.add("wait", github=("issue_closed", "octo/repo#7"))
        self.answer({"number": 7, "state": "open"})
        self.assertEqual(inbox.run_checks(self.config), ([], [], 0))
        self.answer({"number": 7, "state": "closed"})
        self.assertEqual(inbox.run_checks(self.config)[0], [1])
        self.assertEqual(self.calls()[-1][-1], "repos/octo/repo/issues/7")

    def test_failures_leave_the_item_open_and_are_reported(self):
        self.add("wait", github=("issue_closed", "octo/repo#7"))
        cases = [
            ({"code": 4, "stderr": "run gh auth login"}, "gh failed with code 4: run gh auth login"),
            ({"stdout": "<html>"}, "unexpected output"),
            ({"stdout": "[]"}, "unexpected output"),
            ({"stdout": '{"number": 8, "state": "closed"}'}, "unexpected output"),
            ({"stdout": '{"number": 7, "state": "gone"}'}, "unexpected output"),
            ({"stdout": '{"number": 7, "state": "closed", "pull_request": {}}'}, "is a pull request"),
        ]
        for answer, reason in cases:
            with self.subTest(answer=answer):
                self.answer(**answer)
                self.assert_left_open(reason)

    def test_timeout_and_missing_program(self):
        self.add("wait", github=("pr_merged", "octo/repo#1"))
        self.answer({"number": 1, "merged": True}, sleep=30)
        self.config["check"]["gh_timeout_seconds"] = 1
        self.assert_left_open("gh took more than 1 s")
        self.config["check"]["gh_command"] = ["no-such-program-for-inbox"]
        self.assert_left_open("GitHub CLI not found")

    def test_label_met_not_met_and_unevaluable(self):
        self.add("wait", github=("label", "octo/repo#7", "Ready To Ship"))
        self.answer({"number": 7, "labels": [{"name": "other"}]})
        self.assertEqual(inbox.run_checks(self.config), ([], [], 0))
        for broken in ({"number": 7}, {"number": 7, "labels": [{"name": None}]}):
            self.answer(broken)
            self.assert_left_open("unexpected output")
        self.answer({"number": 7, "labels": [{"name": "ready to ship"}], "pull_request": {}})
        self.assertEqual(inbox.run_checks(self.config), ([1], [], 0))
        self.assertEqual(self.calls()[-1][-1], "repos/octo/repo/issues/7")

    def test_milestone_met_not_met_and_unevaluable(self):
        self.add("wait", github=("milestone_closed", "octo/repo#2"))
        self.answer({"number": 2, "state": "open"})
        self.assertEqual(inbox.run_checks(self.config), ([], [], 0))
        self.answer(code=1, stderr="Not Found")
        self.assert_left_open("Not Found")
        self.answer({"number": 2, "state": "closed"})
        self.assertEqual(inbox.run_checks(self.config), ([1], [], 0))
        self.assertEqual(self.calls()[-1][-1], "repos/octo/repo/milestones/2")

    def test_invalid_references_are_refused(self):
        for reference in ("repo#1", "o/..#1", "o/r#0", "o/r#1x", "o/r/s#1", "o/r?x=1#1", "-o/r#1", "o/r"):
            with self.subTest(reference=reference), self.assertRaises(inbox.InboxError):
                self.add("wait", github=("pr_merged", reference))
        with self.assertRaises(inbox.InboxError):
            self.add("wait", github=("pr_merged", "o/r#1"), check_path=str(self.folder))
        self.assertFalse(self.paths["store"].exists())

    def test_an_edited_store_is_validated_before_gh_runs(self):
        self.add("wait", github=("pr_merged", "octo/repo#1"))
        store = json.loads(self.paths["store"].read_text(encoding="utf-8"))
        store["items"][0]["check"]["repo"] = "octo/repo/../../user"
        self.paths["store"].write_text(json.dumps(store), encoding="utf-8")
        self.assert_left_open("OWNER/NAME")
        self.assertEqual(self.calls(), [])

    def test_check_command_reports_the_failure_and_exits_one(self):
        self.answer(code=1, stderr="boom")
        config = self.folder / "custom.toml"
        command = json.dumps(self.config["check"]["gh_command"])
        text = inbox.CONFIG.read_text(encoding="utf-8")
        config.write_text(text.replace('gh_command = ["gh"]', "gh_command = " + command), encoding="utf-8")
        options = ["--config", str(config)]
        for name, path in self.paths.items():
            options += ["--" + name, str(path)]
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(inbox.main(options + ["add", "wait", "--check-pr-merged", "octo/repo#3"]), 0)
            self.assertEqual(inbox.main(options + ["check"]), 1)
        self.assertIn("closed 0", out.getvalue())
        self.assertIn("check of item 1 failed: gh failed with code 1: boom", err.getvalue())

    def test_gh_settings_are_validated(self):
        text = inbox.CONFIG.read_text(encoding="utf-8")
        for old, new in (('["gh"]', '"gh"'), ('["gh"]', "[]"), ("gh_timeout_seconds = 20", "gh_timeout_seconds = 0")):
            path = self.folder / "bad.toml"
            path.write_text(text.replace(old, new), encoding="utf-8")
            with self.subTest(new=new), self.assertRaises(inbox.InboxError):
                inbox.load_config(path, self.paths)


if __name__ == "__main__":
    unittest.main()
