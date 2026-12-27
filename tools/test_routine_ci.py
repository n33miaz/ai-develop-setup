"""The ci command: checks, runs, commit statuses and failed logs."""

import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import routine  # noqa: E402
from routine_testkit import SHA, cp, run_cli  # noqa: E402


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


if __name__ == "__main__":
    unittest.main()
