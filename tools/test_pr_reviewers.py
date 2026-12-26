import contextlib
import io
import json
import re
import tempfile
import tomllib
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

import pr_reviewers

ROOT = Path(__file__).resolve().parent.parent
OPENED = datetime(2030, 1, 1, 12, 0, tzinfo=timezone.utc)
LATE = OPENED + timedelta(minutes=60)
EARLY = OPENED + timedelta(minutes=5)


def stamp(minutes):
    return (OPENED + timedelta(minutes=minutes)).strftime("%Y-%m-%dT%H:%M:%SZ")


def config(required=False, **extra):
    reviewer = {
        "name": "bot",
        "login": r"review-bot(\[bot\])?",
        "check": "bot-check",
        "done": "check",
        "skip_notice": "limit reached",
        "in_progress_notice": "currently reviewing",
        "blocking_severity": [r"\bcritical\b"],
        "minor_severity": [r"\bminor\b"],
        **extra,
    }
    return {"review_required": required, "wait_minutes": 15, "reviewers": [pr_reviewers.parse_reviewer(reviewer)]}


def pull(checks=(), reviews=(), comments=(), threads=()):
    return {
        "createdAt": stamp(0),
        "lastCommitAt": stamp(0),
        "statusCheckRollup": list(checks),
        "reviews": list(reviews),
        "comments": list(comments),
        "reviewThreads": list(threads),
        "reviewDecision": "APPROVED",
    }


def check(conclusion="SUCCESS", status="COMPLETED", started=1):
    return {"name": "bot-check", "status": status, "conclusion": conclusion, "startedAt": stamp(started)}


def said(body, login="review-bot"):
    return {"author": {"login": login}, "body": body}


def thread(body, minutes=1, login="review-bot"):
    return {"path": "a.py", "comments": {"nodes": [{**said(body, login), "createdAt": stamp(minutes)}]}}


class Verdict(unittest.TestCase):
    def verdict(self, pr, cfg=None, now=LATE):
        return pr_reviewers.evaluate(pr, cfg or config(), now)["verdict"]

    def test_blocking_finding_holds(self):
        pr = pull(checks=[check()], threads=[thread("Critical: data loss")])
        self.assertEqual(self.verdict(pr), "held")

    def test_finding_before_last_commit_does_not_hold(self):
        pr = pull(checks=[check()], threads=[thread("critical", minutes=-1)])
        self.assertEqual(self.verdict(pr), "pass")

    def test_minor_finding_is_counted_only(self):
        result = pr_reviewers.evaluate(pull(checks=[check()], threads=[thread("minor nit")]), config(), LATE)
        self.assertEqual((result["verdict"], result["minor"]), ("pass", 1))

    def test_completed_check_counts_as_done(self):
        result = pr_reviewers.evaluate(pull(checks=[check()]), config(required=True), EARLY)
        self.assertEqual((result["verdict"], result["reviewers"]), ("pass", {"bot": "done"}))

    def test_no_signal_inside_window_waits(self):
        self.assertEqual(self.verdict(pull(), now=EARLY), "waiting")

    def test_no_signal_after_window_is_skipped(self):
        result = pr_reviewers.evaluate(pull(), config(), LATE)
        self.assertEqual((result["verdict"], result["reviewers"]), ("pass", {"bot": "skipped"}))

    def test_required_review_blocks_when_skipped_or_absent(self):
        self.assertEqual(self.verdict(pull(), config(required=True)), "missing")
        quota = pull(checks=[check()], comments=[said("Review limit reached")])
        self.assertEqual(self.verdict(quota, config(required=True)), "missing")

    def test_required_review_with_empty_list_blocks(self):
        cfg = {"review_required": True, "wait_minutes": 15, "reviewers": []}
        self.assertEqual(self.verdict(pull(), cfg), "missing")

    def test_running_check_or_notice_holds_past_window(self):
        self.assertEqual(self.verdict(pull(checks=[check(None, "IN_PROGRESS")])), "running")
        self.assertEqual(self.verdict(pull(comments=[said("Currently reviewing")])), "running")

    def test_failed_check_holds_and_later_run_replaces_it(self):
        self.assertEqual(self.verdict(pull(checks=[check("FAILURE")])), "held")
        rerun = pull(checks=[check("SUCCESS", started=2), check("FAILURE", started=1)])
        self.assertEqual(self.verdict(rerun), "pass")

    def test_status_context_is_read(self):
        pending = {"context": "bot-check", "state": "PENDING"}
        self.assertEqual(self.verdict(pull(checks=[pending])), "running")

    def test_submitted_review_counts_as_done(self):
        pr = pull(reviews=[{**said(""), "state": "COMMENTED"}])
        self.assertEqual(self.verdict(pr, config(required=True, done="review")), "pass")

    def test_changes_requested_holds(self):
        pr = {**pull(checks=[check()]), "reviewDecision": "CHANGES_REQUESTED"}
        self.assertEqual(self.verdict(pr), "held")

    def test_look_alike_login_is_ignored(self):
        pr = pull(reviews=[{**said("", "review-bot-fan"), "state": "APPROVED"}])
        self.assertEqual(self.verdict(pr, config(required=True, done="review")), "missing")

    def test_request_comment_is_returned_once(self):
        cfg = config(request_comment="/review")
        self.assertEqual(pr_reviewers.evaluate(pull(), cfg, EARLY)["request"], ["/review"])
        asked = pull(comments=[said("/review", "someone")])
        self.assertEqual(pr_reviewers.evaluate(asked, cfg, EARLY)["request"], [])

    def test_missing_data_is_an_error(self):
        pr = pull()
        del pr["reviewThreads"]
        with self.assertRaises(ValueError):
            pr_reviewers.evaluate(pr, config(), LATE)

    def test_queued_rerun_counts_as_running(self):
        # gh reports a run that has not started without startedAt or with the zero date.
        for conclusion in ("SUCCESS", "FAILURE"):
            for start in ({}, {"startedAt": None}, {"startedAt": "0001-01-01T00:00:00Z"}):
                queued = {"name": "bot-check", "status": "QUEUED", "conclusion": "", **start}
                for checks in ([check(conclusion), queued], [queued, check(conclusion)]):
                    with self.subTest(conclusion=conclusion, start=start, queued_first=checks[0] is queued):
                        self.assertEqual(self.verdict(pull(checks=checks)), "running")

    def test_queued_check_is_not_hidden_by_another_check(self):
        queued = {"name": "bot-lint", "status": "QUEUED", "conclusion": ""}
        self.assertEqual(self.verdict(pull(checks=[check(), queued]), config(check="bot-.*")), "running")

    def test_latest_completed_run_wins_over_older(self):
        """The latest completed run should win over older runs."""
        pr = pull(checks=[
            check("SUCCESS", started=3),  # latest
            check("FAILURE", started=2),  # middle
            check("FAILURE", started=1),  # oldest
        ])
        self.assertEqual(self.verdict(pr), "pass")

    # Issue 2: duplicate reviewer names
    def test_duplicate_reviewer_names_rejected(self):
        """Duplicate reviewer names should be rejected at config load."""
        cfg = {
            "review_required": False,
            "wait_minutes": 15,
            "reviewers": [
                {"name": "bot", "login": "bot", "done": "check", "check": "c1"},
                {"name": "bot", "login": "bot2", "done": "check", "check": "c2"},
            ],
        }
        with self.assertRaises(ValueError) as cm:
            pr_reviewers.load_config_from_dict(cfg)
        self.assertIn("duplicate reviewer name", str(cm.exception).lower())

    def test_evaluate_rejects_duplicate_names(self):
        """evaluate must not collapse duplicate reviewer names into one state."""
        cfg = config()
        cfg["reviewers"].append(dict(cfg["reviewers"][0]))
        with self.assertRaises(ValueError) as cm:
            pr_reviewers.evaluate(pull(), cfg, now=LATE)
        self.assertIn("duplicate reviewer name", str(cm.exception).lower())

    # Issue 3: reviewDecision field required
    def test_review_decision_field_required(self):
        """PR data must include reviewDecision field."""
        pr = pull()
        del pr["reviewDecision"]  # missing
        with self.assertRaises(ValueError) as cm:
            pr_reviewers.evaluate(pr, config(), LATE)
        self.assertIn("reviewdecision", str(cm.exception).lower())

    # Issue 4: non-finite wait_minutes
    def test_nan_wait_minutes_rejected(self):
        """NaN wait_minutes should be rejected."""
        cfg = {"review_required": False, "wait_minutes": float("nan"), "reviewers": []}
        with self.assertRaises(ValueError):
            pr_reviewers.load_config_from_dict(cfg)

    def test_inf_wait_minutes_rejected(self):
        """Infinity wait_minutes should be rejected."""
        cfg = {"review_required": False, "wait_minutes": float("inf"), "reviewers": []}
        with self.assertRaises(ValueError):
            pr_reviewers.load_config_from_dict(cfg)

    def test_neg_inf_wait_minutes_rejected(self):
        """Negative infinity wait_minutes should be rejected."""
        cfg = {"review_required": False, "wait_minutes": float("-inf"), "reviewers": []}
        with self.assertRaises(ValueError):
            pr_reviewers.load_config_from_dict(cfg)

    # Issue 5: reviewers must be a list
    def test_reviewers_not_a_list_rejected(self):
        """reviewers must be a list, not a dict or other type."""
        for bad in ({"name": "bot"}, "not-a-list", 123, None):
            cfg = {"review_required": False, "wait_minutes": 15, "reviewers": bad}
            with self.assertRaises(ValueError) as cm:
                pr_reviewers.load_config_from_dict(cfg)
            self.assertIn("reviewers", str(cm.exception).lower())


class Config(unittest.TestCase):
    def test_default_has_no_reviewer_and_requires_none(self):
        loaded = pr_reviewers.load_config()
        self.assertEqual((loaded["reviewers"], loaded["review_required"]), ([], False))

    def test_invalid_reviewer_is_rejected(self):
        base = {"name": "bot", "login": "bot", "done": "review"}
        for bad in ({"blocking": ["x"]}, {"done": "maybe"}, {"done": "check"}, {"blocking_severity": "x"}, {"login": "("}):
            with self.subTest(bad), self.assertRaises(ValueError):
                pr_reviewers.parse_reviewer({**base, **bad})

    def test_documented_examples_load(self):
        text = (ROOT / "docs" / "pr-reviewers.md").read_text(encoding="utf-8")
        blocks = tomllib.loads(re.search(r"```toml\n(.*?)```", text, re.S).group(1))["reviewers"]
        self.assertEqual([pr_reviewers.parse_reviewer(b)["name"] for b in blocks], ["coderabbit", "cubic"])

    def test_reviewer_is_added_and_removed_by_config_only(self):
        docs = (ROOT / "docs" / "pr-reviewers.md").read_text(encoding="utf-8")
        example = re.search(r"```toml\n(.*?)```", docs, re.S).group(1)
        default = pr_reviewers.CONFIG.read_text(encoding="utf-8")
        added = default.replace("reviewers = []", example)
        data = pull(
            checks=[{**check(), "name": "coderabbit"}],
            threads=[thread("Major: data loss", login="coderabbitai")],
        )
        with tempfile.TemporaryDirectory() as folder:
            path, cfg = Path(folder) / "pr.json", Path(folder) / "reviewers.toml"
            path.write_text(json.dumps(data), encoding="utf-8")
            for text, expected in ((default, 0), (added, 1), (default, 0)):
                cfg.write_text(text, encoding="utf-8")
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(pr_reviewers.main([str(path), "--config", str(cfg)]), expected)

    def test_gate_code_names_no_reviewer(self):
        for module in ("pr_reviewers.py", "check_pr_reviewers.py"):
            code = (ROOT / "tools" / module).read_text(encoding="utf-8")
            with self.subTest(module):
                self.assertNotRegex(code, re.compile("coderabbit|cubic", re.IGNORECASE))

    def test_every_config_field_is_documented(self):
        docs = (ROOT / "docs" / "pr-reviewers.md").read_text(encoding="utf-8")
        rows = set(re.findall(r"^\| `(\w+)` \|", docs, re.M))
        self.assertEqual((pr_reviewers.TOP_KEYS | pr_reviewers.REVIEWER_KEYS) - rows, set())

    def test_exit_codes(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "pr.json"
            for data, expected in ((pull(), 0), ({}, 2), ([], 2)):
                path.write_text(json.dumps(data), encoding="utf-8")
                with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                    self.assertEqual(pr_reviewers.main([str(path)]), expected)


if __name__ == "__main__":
    unittest.main()
