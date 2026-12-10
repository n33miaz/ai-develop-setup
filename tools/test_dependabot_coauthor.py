"""Lock the actors, events and permissions of the dependency co-author workflow."""

import json
import os
import re
import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

from workflow_testkit import ROOT, WORKFLOWS, bash_path, run_bodies, workflow_files, workflow_jobs, write_grants

WORKFLOW = WORKFLOWS / "dependabot-coauthor.yml"
SHA = "0123456789abcdef0123456789abcdef01234567"
BRANCH = "dependabot/cargo/example-1.2.3"
REPO = "example/project"


def pinned(ref):
    """Ação de terceiro fixada por commit, ou workflow deste repositório, que vem do mesmo commit do chamador."""
    local = re.fullmatch(r"\./\.github/workflows/([\w-]+\.yml)", ref)
    if local:
        return (WORKFLOWS / local[1]).is_file()
    return re.fullmatch(r"[\w.-]+/[\w./-]+@[0-9a-f]{40}", ref) is not None


def block(job, key):
    """Linhas logo abaixo de `    <key>` com recuo maior que o da chave."""
    lines = job.splitlines()
    start = lines.index(f"    {key}")
    found = []
    for line in lines[start + 1 :]:
        if line.strip() and not line.startswith("      "):
            break
        found.append(line.strip())
    return [line for line in found if line]


def permissions(job):
    return dict(line.split(": ", 1) for line in block(job, "permissions:"))


def condition(job):
    """As cláusulas do `if:` do job, separadas por `&&`."""
    single = re.search(r"^    if: (?!>)(.+)$", job, re.M)
    text = single[1] if single else " ".join(block(job, "if: >-"))
    return {part.strip() for part in text.split("&&")}


class WorkflowContractTest(unittest.TestCase):
    def setUp(self):
        self.header, self.jobs = workflow_jobs(WORKFLOW)

    def test_only_trigger_is_a_completed_ci_run(self):
        self.assertIn(
            "\non:\n  workflow_run:\n    workflows: [CI]\n    types: [completed]\n\npermissions:\n  contents: read\n",
            self.header,
        )
        for path in workflow_files():
            with self.subTest(workflow=path.name):
                self.assertNotIn("pull_request_target", path.read_text(encoding="utf-8"))

    def test_jobs_and_permissions_are_exact(self):
        self.assertEqual(list(self.jobs), ["coauthor", "report"])
        self.assertEqual(permissions(self.jobs["coauthor"]), {"contents": "write", "actions": "write"})
        self.assertEqual(
            permissions(self.jobs["report"]),
            {"actions": "read", "pull-requests": "read", "statuses": "write"},
        )

    def test_rewrite_only_after_green_dependabot_pull_request(self):
        self.assertEqual(
            condition(self.jobs["coauthor"]),
            {
                "github.event.workflow_run.conclusion == 'success'",
                "github.event.workflow_run.event == 'pull_request'",
                "github.event.workflow_run.actor.login == 'dependabot[bot]'",
                "github.event.workflow_run.head_repository.full_name == github.repository",
                "startsWith(github.event.workflow_run.head_branch, 'dependabot/')",
            },
        )

    def test_report_runs_only_after_this_rewrite(self):
        report = self.jobs["report"]
        self.assertRegex(report, r"(?m)^    needs: coauthor$")
        self.assertEqual(condition(report), {"needs.coauthor.outputs.rewritten != ''"})
        self.assertIn("SHA: ${{ needs.coauthor.outputs.rewritten }}", report)
        self.assertIn("rewritten: ${{ steps.rewrite.outputs.rewritten }}", self.jobs["coauthor"])
        # A saída só existe depois do push e do pedido do CI no mesmo commit.
        script = next(run_bodies(self.jobs["coauthor"]))
        push = script.index("git push --force-with-lease")
        dispatch = script.index("gh workflow run ci.yml")
        output = script.index('echo "rewritten=$(git rev-parse HEAD)" >> "$GITHUB_OUTPUT"')
        self.assertLess(push, dispatch)
        self.assertLess(dispatch, output)

    def test_report_runs_no_repository_code(self):
        report = self.jobs["report"]
        self.assertNotRegex(report, r"(?m)^\s*(?:- )?uses:")
        self.assertNotIn("git ", report)
        script = next(run_bodies(report))
        self.assertEqual(script.count("-X POST"), 1)
        self.assertIn('-X POST "repos/$REPO/statuses/$SHA"', script)

    def test_no_expression_inside_scripts(self):
        for name, job in self.jobs.items():
            for body in run_bodies(job):
                with self.subTest(job=name):
                    self.assertNotIn("${{", body)

    def test_only_the_report_job_can_publish_statuses(self):
        def grants(text):
            return [scope for scope in write_grants(text) if scope in ("statuses", "checks", "write-all")]

        for path in workflow_files():
            _, jobs = workflow_jobs(path)
            header = path.read_text(encoding="utf-8").split("\njobs:\n", 1)[0]
            with self.subTest(workflow=path.name):
                self.assertEqual(grants(header), [])
                for name, job in jobs.items():
                    allowed = path == WORKFLOW and name == "report"
                    self.assertEqual(bool(grants(job)), allowed, name)
                    if allowed:
                        self.assertEqual(grants(job), ["statuses"])

    def test_only_the_coauthor_job_can_dispatch_workflows(self):
        for path in workflow_files():
            text = path.read_text(encoding="utf-8")
            _, jobs = workflow_jobs(path)
            with self.subTest(workflow=path.name):
                self.assertNotIn("actions", write_grants(text.split("\njobs:\n", 1)[0]))
                for name, job in jobs.items():
                    allowed = path == WORKFLOW and name == "coauthor"
                    self.assertEqual("actions" in write_grants(job), allowed, name)

    def test_actions_are_pinned_by_commit(self):
        for path in workflow_files():
            for ref in re.findall(r"^\s*(?:- )?uses: (\S+)", path.read_text(encoding="utf-8"), re.M):
                with self.subTest(workflow=path.name, action=ref):
                    self.assertTrue(pinned(ref), ref)

    def test_only_commits_and_workflows_of_this_repository_count_as_pinned(self):
        for ref in ("actions/checkout@" + "a" * 40, "./.github/workflows/package.yml"):
            self.assertTrue(pinned(ref), ref)
        for ref in (
            "actions/checkout@v7",
            "actions/checkout@main",
            "./.github/workflows/missing.yml",
            "./.github/actions/local",
            "./.github/workflows/../../tools/x.yml",
            "owner/repo/.github/workflows/package.yml@main",
        ):
            self.assertFalse(pinned(ref), ref)


class WriteGrantsTest(unittest.TestCase):
    def test_finds_block_and_inline_grants(self):
        cases = {
            "permissions:\n  statuses: write\n": ["statuses"],
            "permissions: { statuses: write, contents: read }": ["statuses"],
            "permissions: {actions: write}": ["actions"],
            "permissions: {'checks': 'write'}": ["checks"],
            "permissions: write-all": ["write-all"],
            "permissions:\n  contents: read\n": [],
            "# statuses: write\n  contents: read": [],
            "permissions:\n  contents: read # statuses: write\n": [],
            "permissions: { contents: read } # statuses: write": [],
            "permissions: { statuses: write } # actions: write": ["statuses"],
            "permissions: write-all # contents: write": ["write-all"],
        }
        for text, expected in cases.items():
            with self.subTest(text=text):
                self.assertEqual(write_grants(text), expected)

    def test_inline_mapping_variants(self):
        cases = {
            "permissions: { contents: write }": ["contents"],
            "permissions: { id-token: write }": ["id-token"],
            "permissions:   {   id-token:   write ,  contents:read  ,  actions : write }": ["id-token", "actions"],
            "permissions: {id-token: write,contents: write}": ["id-token", "contents"],
            'permissions: { "id-token": "write" }': ["id-token"],
            "permissions: {\n  contents: write,\n  id-token: write\n}": ["contents", "id-token"],
            "permissions: { contents: read, id-token: none }": [],
            "permissions: { contents: read, pull-requests: read }": [],
        }
        for text, expected in cases.items():
            with self.subTest(text=text):
                self.assertEqual(write_grants(text), expected)

    def test_block_mapping_still_detected(self):
        text = "permissions:\n  contents: read\n  id-token: write\n  actions: write\n"
        self.assertEqual(write_grants(text), ["id-token", "actions"])

    def test_apostrophe_in_value_does_not_open_quote(self):
        # The apostrophe in "Don't" should NOT open a YAML quote,
        # so the inline comment should be stripped and not count as a grant.
        text = "name: Don't publish # statuses: write"
        self.assertEqual(write_grants(text), [])


def ci_run(**changes):
    run = {
        "id": 77,
        "run_number": 5,
        "run_attempt": 1,
        "html_url": "https://github.com/example/project/actions/runs/77",
        "status": "completed",
        "conclusion": "success",
        "head_sha": SHA,
        "head_branch": BRANCH,
        "path": ".github/workflows/ci.yml",
        "event": "workflow_dispatch",
        "actor": {"login": "github-actions[bot]"},
        "triggering_actor": {"login": "github-actions[bot]"},
        "head_repository": {"full_name": REPO},
    }
    run.update(changes)
    return run


def ci_jobs(**changes):
    names = ["commits", "secrets", "changes", "rust", "ui", "ci-ok"]
    jobs = [
        {"name": name, "head_sha": SHA, "conclusion": "skipped" if name == "commits" else "success"}
        for name in names
    ]
    for name, fields in changes.items():
        next(job for job in jobs if job["name"] == name).update(fields)
    return {"total_count": len(jobs), "jobs": jobs}


def open_pr(**changes):
    pr = {
        "number": 9,
        "author": {"login": "app/dependabot"},
        "baseRefName": "develop",
        "headRefOid": SHA,
        "isCrossRepository": False,
    }
    pr.update(changes)
    return [pr]


DOUBLES = r'''
gh() {
    case "$*" in
        "api repos/$REPO/actions/workflows/ci.yml/runs?event=workflow_dispatch&head_sha=$SHA&per_page=20")
            echo runs >> calls
            if [[ -n "$FAIL_FIRST" ]] && (( $(grep -c '^runs$' calls) == 1 )); then
                echo 'gh: Bad Gateway (HTTP 502)' >&2
                return 1
            fi
            if (( $(grep -c '^runs$' calls) >= RUN_AFTER )); then cat runs.json; else cat pending.json; fi ;;
        "api repos/$REPO/actions/runs/77/attempts/1/jobs?per_page=100")
            echo jobs >> calls
            cat jobs.json ;;
        "pr list --repo $REPO --state open --head $BRANCH --json number,author,baseRefName,headRefOid,isCrossRepository")
            echo prs >> calls
            cat prs.json ;;
        "api -X POST repos/$REPO/statuses/$SHA "*)
            echo "status $*" >> calls ;;
        *) echo "unexpected gh call: $*" >&2; return 1 ;;
    esac
}
sleep() { echo "sleep $1" >> calls; }
jq() { command jq "$@" | tr -d '\r'; }
'''


@unittest.skipUnless(shutil.which("jq") and bash_path(), "requires bash and jq")
class ReportScriptTest(unittest.TestCase):
    def run_report(self, runs, jobs=None, prs=None, run_after=1, sha=SHA, poll_limit=3, fail_first=False):
        _, workflow = workflow_jobs(WORKFLOW)
        script = textwrap.dedent(next(run_bodies(workflow["report"])))
        scratch = ROOT / ".test-tmp"
        scratch.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="dependency-report-", dir=scratch) as directory:
            folder = Path(directory)
            pending = [dict(run, status="in_progress", conclusion=None) for run in runs]
            (folder / "pending.json").write_text(json.dumps({"workflow_runs": pending}))
            (folder / "runs.json").write_text(json.dumps({"workflow_runs": runs}))
            (folder / "jobs.json").write_text(json.dumps(jobs or ci_jobs()))
            (folder / "prs.json").write_text(json.dumps(open_pr() if prs is None else prs))
            (folder / "calls").touch()
            env = dict(
                os.environ, GH_TOKEN="unused", REPO=REPO, BRANCH=BRANCH, SHA=sha,
                POLL_LIMIT=str(poll_limit), POLL_SECONDS="7", RUN_AFTER=str(run_after),
                FAIL_FIRST="1" if fail_first else "",
            )
            result = subprocess.run(
                [bash_path(), "-c", DOUBLES + script], cwd=folder, env=env, capture_output=True,
                encoding="utf-8",
            )
            return result, (folder / "calls").read_text().splitlines()

    def statuses(self, calls):
        return [call for call in calls if call.startswith("status ")]

    def test_mirrors_ci_ok_of_the_finished_dispatch(self):
        result, calls = self.run_report([ci_run()], run_after=2)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls[:5], ["runs", "sleep 7", "runs", "jobs", "prs"])
        self.assertEqual(len(calls), 6)
        status = calls[5]
        for part in (
            f"api -X POST repos/{REPO}/statuses/{SHA}",
            "-f state=success",
            "-f context=ci-ok",
            "-f target_url=https://github.com/example/project/actions/runs/77",
        ):
            self.assertIn(part, status)

    def test_api_error_while_waiting_keeps_polling(self):
        result, calls = self.run_report([ci_run()], fail_first=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls[:5], ["runs", "sleep 7", "runs", "jobs", "prs"])
        self.assertEqual(len(self.statuses(calls)), 1)

    def test_failed_or_incomplete_ci_publishes_nothing(self):
        cases = {
            "run failed": ([ci_run(conclusion="failure")], None),
            "ci-ok failed": ([ci_run()], ci_jobs(**{"ci-ok": {"conclusion": "failure"}})),
            "job cancelled": ([ci_run()], ci_jobs(rust={"conclusion": "cancelled"})),
            "job timed out": ([ci_run()], ci_jobs(ui={"conclusion": "timed_out"})),
            "job on other commit": ([ci_run()], ci_jobs(rust={"head_sha": "f" * 40})),
            "jobs not all listed": ([ci_run()], dict(ci_jobs(), total_count=9)),
            "ci-ok missing": (
                [ci_run()],
                {"total_count": 1, "jobs": [{"name": "rust", "head_sha": SHA, "conclusion": "success"}]},
            ),
        }
        for label, (runs, jobs) in cases.items():
            with self.subTest(label):
                result, calls = self.run_report(runs, jobs)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.statuses(calls), [])
                self.assertNotIn("prs", calls)

    def test_runs_from_other_actors_or_commits_are_ignored(self):
        cases = {
            "manual dispatch": ci_run(triggering_actor={"login": "someone"}),
            "other actor": ci_run(actor={"login": "someone"}),
            "pull request event": ci_run(event="pull_request"),
            "other workflow": ci_run(path=".github/workflows/other.yml"),
            "other commit": ci_run(head_sha="f" * 40),
            "other branch": ci_run(head_branch="dependabot/cargo/other"),
            "fork": ci_run(head_repository={"full_name": "someone/project"}),
        }
        for label, run in cases.items():
            with self.subTest(label):
                result, calls = self.run_report([run])
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(calls, ["runs", "sleep 7", "runs", "sleep 7", "runs", "sleep 7"])

    def test_latest_matching_dispatch_wins(self):
        older = ci_run(id=70, run_number=4, conclusion="failure")
        result, calls = self.run_report([older, ci_run()])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.statuses(calls)), 1)

    def test_moved_pull_request_head_publishes_nothing(self):
        for label, prs in {
            "head moved": open_pr(headRefOid="f" * 40),
            "closed": [],
            "other base": open_pr(baseRefName="main"),
            "other author": open_pr(author={"login": "someone"}),
            "fork": open_pr(isCrossRepository=True),
        }.items():
            with self.subTest(label):
                result, calls = self.run_report([ci_run()], prs=prs)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(calls, ["runs", "jobs", "prs"])

    def test_invalid_commit_is_rejected_before_any_call(self):
        result, calls = self.run_report([ci_run()], sha="HEAD")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, [])


if __name__ == "__main__":
    unittest.main()
