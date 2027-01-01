"""Run the steps that choose the CI jobs: the path filter, the reuse of a green run and the ci-ok verdict."""

import io
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import threading
import unittest
from pathlib import Path
from unittest import mock

import ci_reuse
from workflow_testkit import ROOT, WORKFLOWS, bash_path, run_bodies, workflow_jobs

BEFORE = "1" * 40
AFTER = "2" * 40
BASE = "3" * 40
HEAD = "4" * 40

# Jobs that build the core, which embeds files of `defaults/`.
CORE_JOBS = {"shell", "pty", "fs", "storage", "vault"}
LAUNCHER_DEFAULTS = {"harnesses", "host-tuning", "installer", "launcher", "machine-facts", "readiness", "release-keys"}

# Records each call on stderr; stdout is the changed file list the script captures.
GIT_DOUBLE = r'''
git() {
    echo "git $*" >&2
    printf '%s\n' "$CHANGED_FILES"
}
'''


def filter_step():
    """Declared env and script of the filter step, plus the outputs the `changes` job publishes."""
    job = workflow_jobs(WORKFLOWS / "ci.yml")[1]["changes"]
    step = job.split("      - name: Filtrar por caminho\n", 1)[1]
    declared = step.split("        env:\n", 1)[1].split("        run: |\n", 1)[0]
    env = {}
    for key, value in re.findall(r"^          (\w+): (.+)$", declared, re.M):
        if value.startswith("'"):
            value = value[1:-1].replace("''", "'")
        env[key] = value
    outputs = set(re.findall(r"steps\.filter\.outputs\.([\w-]+)", job))
    return env, textwrap.dedent(next(run_bodies(step))), outputs


@unittest.skipUnless(bash_path(), "requires bash")
class PathFilterTest(unittest.TestCase):
    def run_filter(self, event, ref, files="docs/risks.md", before=BEFORE):
        declared, script, outputs = filter_step()
        pull_request = event == "pull_request"
        # Values are keyed by expression, so an input the step does not declare stays unset and fails the script.
        context = {
            "${{ github.event_name }}": event,
            "${{ github.ref }}": ref,
            "${{ github.event.pull_request.base.sha }}": BASE if pull_request else "",
            "${{ github.event.pull_request.head.sha }}": HEAD if pull_request else "",
            "${{ github.event.before }}": "" if pull_request else before,
            "${{ github.sha }}": AFTER,
        }
        env = dict(os.environ)
        env.pop("REF", None)
        env.update({key: context.get(value, value) for key, value in declared.items()})
        scratch = ROOT / ".test-tmp"
        scratch.mkdir(exist_ok=True)
        handle, output = tempfile.mkstemp(prefix="ci-filter-", dir=scratch)
        os.close(handle)
        self.addCleanup(os.remove, output)
        env.update(CHANGED_FILES=files, GITHUB_OUTPUT=Path(output).relative_to(ROOT).as_posix())
        result = subprocess.run(
            [bash_path(), "-c", GIT_DOUBLE + script], cwd=ROOT, env=env, capture_output=True,
            encoding="utf-8",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        selected = dict(line.split("=", 1) for line in Path(output).read_text(encoding="utf-8").splitlines())
        self.assertTrue(outputs)
        self.assertEqual(set(selected), outputs)
        return selected, [line for line in result.stderr.splitlines() if line.startswith("git ")]

    def test_push_to_develop_selects_every_job(self):
        selected, calls = self.run_filter("push", "refs/heads/develop")
        self.assertEqual(set(selected.values()), {"true"}, selected)
        self.assertEqual(calls, [])

    def test_pull_request_with_only_docs_skips_the_conditional_jobs(self):
        selected, calls = self.run_filter("pull_request", "refs/pull/1/merge")
        self.assertEqual(set(selected.values()), {"false"}, selected)
        self.assertEqual(calls, [f"git diff --name-only {BASE}...{HEAD}"])

    def test_pull_request_selects_the_jobs_of_the_changed_paths(self):
        selected, _ = self.run_filter("pull_request", "refs/pull/1/merge", files="crates/ptyhost/src/lib.rs")
        self.assertEqual(selected["pty"], "true")
        self.assertEqual(selected["ui"], "false")

    def selected_jobs(self, path):
        selected, _ = self.run_filter("pull_request", "refs/pull/1/merge", files=path)
        return {job for job, value in selected.items() if value == "true"}

    def test_a_new_defaults_file_selects_the_core_jobs(self):
        for path in ("defaults/new-file.toml", "defaults/instructions/new-file.md"):
            with self.subTest(path):
                self.assertEqual(self.selected_jobs(path), CORE_JOBS)

    def test_every_defaults_file_selects_the_core_jobs(self):
        files = sorted((ROOT / "defaults").glob("*.toml"))
        self.assertLessEqual(LAUNCHER_DEFAULTS, {file.stem for file in files})
        for file in files:
            with self.subTest(file.name):
                launcher = {"launcher"} if file.stem in LAUNCHER_DEFAULTS else set()
                self.assertEqual(self.selected_jobs(f"defaults/{file.name}"), CORE_JOBS | launcher)

    def test_only_the_defaults_folder_counts_as_defaults(self):
        for path in ("defaults.toml", "docs/defaults/queue.toml"):
            with self.subTest(path):
                self.assertEqual(self.selected_jobs(path), set())

    def test_source_paths_select_their_jobs(self):
        everything = CORE_JOBS | {"launcher"}
        for path, jobs in {
            "crates/core/src/lib.rs": CORE_JOBS,
            "crates/child-env/src/lib.rs": everything,
            "crates/contracts/src/lib.rs": everything | {"contracts"},
            "contracts/schemas/example.json": everything | {"contracts", "ui"},
            "crates/storage/src/lib.rs": {"shell", "pty", "storage"},
            "crates/memory/src/lib.rs": {"storage"},
            "crates/memory-cli/src/lib.rs": {"storage"},
            "crates/daemon/src/lib.rs": {"shell", "pty"},
            "crates/ptyhost/src/lib.rs": {"shell", "pty"},
            "crates/testkit/src/lib.rs": {"shell", "pty", "launcher"},
            "crates/private-dir/src/lib.rs": {"shell", "pty", "storage", "vault", "launcher"},
            "crates/launcher/src/lib.rs": {"shell", "launcher"},
            "crates/shell/src/lib.rs": {"shell"},
            "crates/e2e/src/lib.rs": {"shell"},
            "crates/adapters/api/src/lib.rs": {"shell", "pty"},
            "crates/adapters/fs/src/lib.rs": {"shell", "pty", "fs"},
            "crates/adapters/vault/src/lib.rs": {"shell", "pty", "storage", "vault"},
            "crates/adapters/claude/src/lib.rs": {"shell", "pty", "storage", "vault"},
            "crates/adapters/codex/src/lib.rs": {"shell", "pty", "storage", "vault"},
            "crates/adapters/antigravity/src/lib.rs": {"shell", "pty", "vault"},
            "crates/adapters/qwen/src/lib.rs": {"vault"},
            "crates/adapters/memory-import/src/lib.rs": {"storage"},
            "ui/src/main.ts": {"shell", "ui"},
            "tools/smoke_desktop.py": {"shell"},
            "tools/check_web_terminal_origin.py": {"shell"},
            "tools/start-web-terminal.ps1": {"shell"},
            ".github/scripts/run-unelevated.ps1": {"shell"},
            "tools/test-start-web-terminal.ps1": {"shell"},
            "tools/test_ci_unelevated.py": {"shell"},
            "tools/check_script.py": {"launcher"},
            "tools/check_script.ps1": {"launcher"},
            "tools/machine_facts.py": {"launcher"},
            "tools/test_check_script.py": {"launcher"},
            ".github/workflows/ci.yml": everything,
            "Cargo.lock": everything,
            "Cargo.toml": everything,
            "rust-toolchain.toml": everything | {"contracts"},
            ".cargo/config.toml": everything,
        }.items():
            with self.subTest(path):
                self.assertEqual(self.selected_jobs(path), jobs)

    def test_push_to_another_branch_follows_the_pushed_range(self):
        for ref in ("refs/heads/main", "refs/heads/develop-next"):
            with self.subTest(ref):
                selected, calls = self.run_filter("push", ref)
                self.assertEqual(set(selected.values()), {"false"}, selected)
                self.assertEqual(calls, [f"git diff --name-only {BEFORE}..{AFTER}"])

    def test_push_without_a_known_base_selects_every_job(self):
        selected, calls = self.run_filter("push", "refs/heads/main", before="0" * 40)
        self.assertEqual(set(selected.values()), {"true"}, selected)
        self.assertEqual(calls, [])


SHA = "a" * 40
RUN_ID = 100
PULL = "7"
REPOSITORY = 500


def ci_run(number, conclusion="success", **changes):
    run = {
        "id": number, "event": "pull_request", "head_sha": SHA, "head_branch": "ci/x", "run_attempt": 1,
        "status": "completed", "conclusion": conclusion, "head_repository": {"id": REPOSITORY},
    }
    run.update(changes)
    return run


def ci_jobs(base="develop", pull=PULL, verdict="success", rust="success", secrets="success", changes="success"):
    steps = [{"name": "Set up job"}, {"name": ci_reuse.STEP_NAME % (pull, base), "conclusion": "success"}]
    results = {"rust": rust, "secrets": secrets, "ci-ok": verdict}
    return [{"name": "changes", "conclusion": changes, "steps": steps}] + [
        {"name": name, "conclusion": result, "steps": []} for name, result in results.items()
    ]


def reused_jobs(**changes):
    return ci_jobs(rust="skipped", secrets="skipped", **changes)


class ReuseTest(unittest.TestCase):
    def decide(self, runs, jobs=None, edit="true", base="develop", total=None, listed=None, attempt="1", **values):
        """Answer of the script, its log and the paths it asked the API for."""
        jobs = {1: ci_jobs()} if jobs is None else jobs
        asked = []

        def fetch(path, timeout):
            asked.append(path)
            if path.startswith("actions/workflows/"):
                if isinstance(runs, Exception):
                    raise runs
                return {"total_count": len(runs) if listed is None else listed, "workflow_runs": runs}
            found = jobs[int(path.split("/")[2])]
            return {"total_count": len(found) if total is None else total, "jobs": found}

        env = {
            "SAME_COMMIT_EDIT": edit, "HEAD_SHA": SHA, "HEAD_REF": "ci/x", "BASE_REF": base, "GITHUB_RUN_ID": str(RUN_ID),
            "GITHUB_RUN_ATTEMPT": attempt, "PR_NUMBER": PULL, "HEAD_REPO_ID": str(REPOSITORY),
        }
        env.update(values)
        log = io.StringIO()
        return ci_reuse.decide(env, fetch, log), log.getvalue(), asked

    def test_edit_of_a_green_commit_reuses_the_run(self):
        reuse, log, asked = self.decide([ci_run(RUN_ID, None, status="in_progress"), ci_run(1)])
        self.assertTrue(reuse, log)
        self.assertEqual(asked[0], f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={SHA}&per_page=100")

    def test_any_other_event_asks_nothing_and_runs_everything(self):
        for edit in ("false", "", "True"):
            with self.subTest(edit):
                reuse, _, asked = self.decide([ci_run(1)], edit=edit)
                self.assertFalse(reuse)
                self.assertEqual(asked, [])

    def test_a_run_started_again_asks_nothing_and_runs_everything(self):
        # Its first attempt may have failed in jobs that an older green run would hide.
        for attempt in ("2", "10", ""):
            with self.subTest(attempt):
                reuse, log, asked = self.decide([ci_run(RUN_ID, None, status="in_progress"), ci_run(1)], attempt=attempt)
                self.assertFalse(reuse)
                self.assertIn("roda tudo", log)
                self.assertEqual(asked, [])

    def test_everything_runs_without_a_green_run_of_the_same_commit_and_base(self):
        green = ci_run(1)
        for label, runs, jobs in (
            ("no run", [], None),
            ("only this run", [ci_run(RUN_ID)], {RUN_ID: ci_jobs()}),
            ("newer run", [ci_run(RUN_ID + 1)], {RUN_ID + 1: ci_jobs()}),
            ("failed", [ci_run(1, "failure")], None),
            ("timed out", [ci_run(1, "timed_out")], None),
            ("waiting for approval", [ci_run(1, "action_required")], None),
            ("cancelled", [ci_run(1, "cancelled")], None),
            ("still running", [ci_run(1, None, status="in_progress")], None),
            ("failed after the green one", [ci_run(2, "failure"), green], {1: ci_jobs(), 2: ci_jobs()}),
            ("running after the green one", [ci_run(2, None, status="queued"), green], {1: ci_jobs(), 2: []}),
            ("cancelled at work after the green one", [ci_run(2, "cancelled"), green], {1: ci_jobs(), 2: ci_jobs()}),
            ("other commit", [ci_run(1, head_sha="b" * 40)], None),
            ("other branch", [ci_run(1, head_branch="ci/y")], None),
            ("manual run", [ci_run(1, event="workflow_dispatch")], None),
            ("other base", [green], {1: ci_jobs(base="main")}),
            ("other base after the green one", [ci_run(2), green], {1: ci_jobs(), 2: ci_jobs(base="main")}),
            ("run of an older workflow", [green], {1: [{"name": "ci-ok", "conclusion": "success"}]}),
            ("ci-ok skipped", [green], {1: ci_jobs(verdict="skipped")}),
            ("closed pull request only", [ci_run(1, "skipped")], None),
        ):
            with self.subTest(label):
                self.assertFalse(self.decide(runs, jobs)[0])

    def test_a_run_of_another_pull_request_is_no_proof(self):
        self.assertFalse(self.decide([ci_run(1)], {1: ci_jobs(pull="8")})[0])
        # The number is compared whole.
        self.assertFalse(self.decide([ci_run(1)], {1: ci_jobs(pull="77")})[0])
        self.assertFalse(self.decide([ci_run(2), ci_run(1)], {1: ci_jobs(), 2: ci_jobs(pull="8")})[0])

    def test_two_forks_with_the_same_branch_name_do_not_share_a_run(self):
        other = ci_run(2, head_repository={"id": REPOSITORY + 1})
        jobs = {1: ci_jobs(), 2: ci_jobs()}
        self.assertFalse(self.decide([other], jobs)[0])
        reuse, log, asked = self.decide([other, ci_run(1)], jobs)
        self.assertTrue(reuse, log)
        self.assertIn("execução 1 verde", log)
        self.assertNotIn("actions/runs/2/jobs?per_page=100", asked)

    def test_everything_runs_when_the_pull_request_is_unknown(self):
        for values in ({"PR_NUMBER": ""}, {"HEAD_REPO_ID": ""}):
            with self.subTest(values):
                self.assertFalse(self.decide([ci_run(1)], {1: ci_jobs(pull="")}, **values)[0])
        self.assertFalse(self.decide([ci_run(1, head_repository=None)])[0])

    def decide_slowly(self, delay, reuses):
        """Answer after `reuses` text edits of one green run, and the seconds that a fake clock counted."""
        now = [1000.0]
        runs = [ci_run(number) for number in range(1, reuses + 2)]

        def fetch(path, timeout):
            now[0] += min(delay, timeout)
            if delay > timeout:
                raise TimeoutError
            if path.startswith("actions/workflows/"):
                return {"total_count": len(runs), "workflow_runs": runs}
            found = ci_jobs() if path.split("/")[2] == "1" else reused_jobs()
            return {"total_count": len(found), "jobs": found}

        env = {
            "SAME_COMMIT_EDIT": "true", "HEAD_SHA": SHA, "HEAD_REF": "ci/x", "BASE_REF": "develop", "PR_NUMBER": PULL,
            "HEAD_REPO_ID": str(REPOSITORY), "GITHUB_RUN_ID": str(RUN_ID), "GITHUB_RUN_ATTEMPT": "1",
        }
        with mock.patch("time.monotonic", lambda: now[0]):
            return ci_reuse.decide(env, fetch, io.StringIO()), now[0] - 1000

    def test_the_whole_search_has_one_deadline(self):
        for delay in (1, 7, 14, 1000):
            with self.subTest(delay):
                reuse, spent = self.decide_slowly(delay, reuses=98)
                self.assertFalse(reuse)
                self.assertLessEqual(spent, ci_reuse.SEARCH_SECONDS)
        self.assertEqual(self.decide_slowly(0.1, reuses=98)[0], True)

    def test_the_deadline_leaves_most_of_the_job_to_the_path_filter(self):
        job = workflow_jobs(WORKFLOWS / "ci.yml")[1]["changes"]
        minutes = int(re.search(r"(?m)^    timeout-minutes: (\d+)$", job)[1])
        self.assertLessEqual(ci_reuse.SEARCH_SECONDS * 2, minutes * 60)

    def test_a_request_that_never_ends_is_left_behind(self):
        never = threading.Event()
        self.addCleanup(never.set)
        with self.assertRaises(TimeoutError):
            ci_reuse.within(0.01, never.wait)
        self.assertEqual(ci_reuse.within(5, lambda: "answer"), "answer")
        with self.assertRaises(KeyError):
            ci_reuse.within(5, lambda: {}["gone"])

    def test_runs_that_did_nothing_do_not_hide_the_green_one(self):
        runs = [ci_run(3, "cancelled"), ci_run(2, "skipped"), ci_run(1)]
        self.assertTrue(self.decide(runs, {1: ci_jobs(), 3: []})[0])
        self.assertFalse(self.decide(runs, {1: ci_jobs(), 3: []}, total=5)[0])

    def test_a_reuse_does_not_hide_the_full_run_that_failed_when_started_again(self):
        full, first_edit = ci_run(1), ci_run(2)
        jobs = {1: ci_jobs(), 2: reused_jobs()}
        self.assertTrue(self.decide([full], jobs)[0])
        reuse, log, _ = self.decide([first_edit, full], jobs)
        self.assertTrue(reuse, log)
        self.assertIn("execução 1 verde", log)
        # Started again, the full run keeps its id and stays older than the edit that reused it.
        for result in ("failure", "cancelled", "timed_out"):
            with self.subTest(result):
                again = ci_run(1, result, run_attempt=2)
                self.assertFalse(self.decide([first_edit, again], jobs)[0])
        self.assertFalse(self.decide([first_edit, ci_run(1, None, status="queued", run_attempt=2)], jobs)[0])
        self.assertTrue(self.decide([first_edit, ci_run(1, run_attempt=2)], jobs)[0])

    def test_a_failed_later_attempt_counts_wherever_the_run_is(self):
        jobs = {1: ci_jobs(), 2: ci_jobs(), RUN_ID + 1: ci_jobs()}
        again = ci_run(1, "failure", run_attempt=2)
        self.assertFalse(self.decide([ci_run(2), again], jobs)[0])
        self.assertFalse(self.decide([ci_run(2), ci_run(1, "cancelled", run_attempt=2)], {1: [], 2: ci_jobs()})[0])
        self.assertFalse(self.decide([ci_run(RUN_ID + 1, "failure"), ci_run(2)], jobs)[0])
        self.assertTrue(self.decide([ci_run(2), ci_run(1, "failure")], jobs)[0])

    def test_only_a_full_run_is_proof(self):
        for label, jobs in (
            ("only a reuse", reused_jobs()),
            ("rust skipped", ci_jobs(rust="skipped")),
            ("secrets skipped", ci_jobs(secrets="skipped")),
            ("nothing decided", reused_jobs(changes="failure")),
            ("jobs missing", [job for job in ci_jobs() if job["name"] != "rust"]),
        ):
            with self.subTest(label):
                self.assertFalse(self.decide([ci_run(1)], {1: jobs})[0])

    def test_a_reuse_that_failed_over_the_text_does_not_hide_the_full_run(self):
        jobs = {1: ci_jobs(), 2: reused_jobs(verdict="failure")}
        self.assertTrue(self.decide([ci_run(2, "failure"), ci_run(1)], jobs)[0])

    def test_everything_runs_when_the_list_of_runs_is_incomplete(self):
        self.assertFalse(self.decide([ci_run(1)], listed=101)[0])

    def test_the_order_of_the_answer_does_not_matter(self):
        self.assertFalse(self.decide([ci_run(1), ci_run(2, "failure")])[0])

    def test_everything_runs_when_the_question_fails(self):
        for error in (OSError("HTTP 502"), ValueError("not JSON"), KeyError("workflow_runs"), TypeError("null")):
            with self.subTest(type(error).__name__):
                reuse, log, _ = self.decide(error)
                self.assertFalse(reuse)
                self.assertIn("roda tudo", log)

    def test_the_script_answers_false_without_a_working_api(self):
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "output"
            env = dict(
                os.environ, SAME_COMMIT_EDIT="true", HEAD_SHA=SHA, HEAD_REF="x", BASE_REF="develop", GITHUB_RUN_ID="9",
                GITHUB_RUN_ATTEMPT="1", PR_NUMBER=PULL, HEAD_REPO_ID=str(REPOSITORY), GITHUB_OUTPUT=str(output), GITHUB_API_URL="http://127.0.0.1:9", GITHUB_REPOSITORY="a/b",
                GITHUB_TOKEN="synthetic", no_proxy="*",
            )
            subprocess.run([sys.executable, str(ROOT / "tools/ci_reuse.py")], env=env, check=True, capture_output=True)
            self.assertEqual(output.read_text(encoding="utf-8"), "reuse=false\n")


OPEN = "github.event.pull_request.state != 'closed'"
SAME_COMMIT_EDIT = "github.event.action == 'edited' && !github.event.changes.base"


class RepeatedRunLayoutTest(unittest.TestCase):
    def setUp(self):
        self.header, self.jobs = workflow_jobs(WORKFLOWS / "ci.yml")

    def field(self, job, name):
        found = re.search(rf"(?m)^    {name}: (.+)$", self.jobs[job])
        return found[1] if found else ""

    def test_nothing_runs_for_a_closed_pull_request(self):
        self.assertEqual(self.field("changes", "if"), OPEN)
        self.assertTrue(self.field("fix-tests", "if").startswith(f"{OPEN} && "))
        self.assertEqual(self.field("terms", "if"), f"{OPEN} && vars.TERMS_CHECK == 'on'")
        self.assertEqual(self.field("ci-ok", "if"), f"always() && {OPEN}")
        for job in set(self.jobs) - {"changes", "fix-tests", "terms", "ci-ok"}:
            with self.subTest(job):
                self.assertEqual(self.field(job, "needs"), "changes")
                self.assertNotRegex(self.field(job, "if"), r"always\(|cancelled\(|failure\(")

    def test_a_closed_pull_request_gets_no_check_named_ci_ok(self):
        # A skipped job counts as a passed required check.
        self.assertEqual(
            self.field("ci-ok", "name"), "${{ github.event.pull_request.state == 'closed' && 'closed' || 'ci-ok' }}"
        )

    def test_an_edit_of_the_text_waits_for_the_run_in_progress(self):
        self.assertIn("  group: ci-${{ github.event.pull_request.number || github.run_id }}\n", self.header)
        self.assertIn(
            "  cancel-in-progress: ${{ github.event_name == 'pull_request' && !(%s) }}\n" % SAME_COMMIT_EDIT, self.header
        )

    def test_only_the_job_that_decides_reads_the_runs(self):
        text = (WORKFLOWS / "ci.yml").read_text(encoding="utf-8")
        self.assertEqual(text.count("actions: read"), 1)
        self.assertIn("    permissions:\n      contents: read\n      actions: read\n", self.jobs["changes"])

    def test_the_answer_reaches_every_job_that_depends_only_on_the_commit(self):
        changes = self.jobs["changes"]
        self.assertIn("      - name: %s\n" % (ci_reuse.STEP_NAME % ("${{ github.event.pull_request.number }}", "${{ github.base_ref }}")), changes)
        self.assertIn("          PR_NUMBER: ${{ github.event.pull_request.number }}\n", changes)
        self.assertIn("          HEAD_REPO_ID: ${{ github.event.pull_request.head.repo.id }}\n", changes)
        self.assertIn("      reuse: ${{ github.event_name == 'pull_request' && steps.reuse.outputs.reuse }}\n", changes)
        self.assertIn("          SAME_COMMIT_EDIT: ${{ %s }}\n" % SAME_COMMIT_EDIT, changes)
        # Without the filter step every output is empty, and an empty output selects no job.
        self.assertRegex(changes, r"id: filter\n +if: steps\.reuse\.outputs\.reuse != 'true'\n")
        # One reads the text; the other, a list and a switch kept outside the repository.
        for job in ("fix-tests", "terms"):
            self.assertNotIn("outputs.reuse", self.jobs[job])
        for job in set(self.jobs) - {"changes", "fix-tests", "terms", "ci-ok"}:
            with self.subTest(job):
                self.assertRegex(
                    self.field(job, "if"),
                    r"needs\.changes\.outputs\.reuse != 'true'|^needs\.changes\.outputs\.\w+ == 'true'",
                )

    def test_ci_ok_needs_every_job(self):
        needs = set(self.field("ci-ok", "needs").strip("[]").split(", "))
        self.assertEqual(needs, set(self.jobs) - {"ci-ok"})


@unittest.skipUnless(bash_path(), "requires bash")
class VerdictTest(unittest.TestCase):
    ALWAYS = ("changes", "secrets", "rust")

    def verdict(self, reuse="false", edit="false", others="success skipped", attempt="1", **results):
        job = workflow_jobs(WORKFLOWS / "ci.yml")[1]["ci-ok"]
        for name in self.ALWAYS:
            self.assertIn("${{ needs.%s.result }}" % name, job)
        always = " ".join(results.get(name, "success") for name in self.ALWAYS)
        env = dict(
            os.environ, RESULTS=f"{always} {others}", ALWAYS=always, REUSE=reuse, SAME_COMMIT_EDIT=edit,
            GITHUB_RUN_ATTEMPT=attempt,
        )
        script = textwrap.dedent(next(run_bodies(job)))
        return subprocess.run([bash_path(), "-c", script], env=env, capture_output=True).returncode

    def test_green_runs_pass(self):
        self.assertEqual(self.verdict(), 0)
        self.assertEqual(self.verdict(edit="true"), 0)
        skipped = dict.fromkeys(("secrets", "rust"), "skipped")
        self.assertEqual(self.verdict(reuse="true", edit="true", **skipped), 0)

    def test_a_failed_or_cancelled_job_fails(self):
        for reuse, edit in (("false", "false"), ("true", "true")):
            for result in ("failure", "cancelled"):
                with self.subTest(reuse=reuse, result=result):
                    self.assertNotEqual(self.verdict(reuse=reuse, edit=edit, others=result), 0)

    def test_a_skipped_job_needs_the_answer(self):
        for job in ("changes", "secrets", "rust"):
            for reuse in ("false", ""):
                with self.subTest(job=job, reuse=reuse):
                    self.assertNotEqual(self.verdict(reuse=reuse, edit="true", **{job: "skipped"}), 0)

    def test_the_answer_counts_only_for_an_edit_of_the_text(self):
        for reuse, edit in (("true", "false"), ("true", ""), ("", "true"), ("", "false"), ("yes", "true")):
            with self.subTest(reuse=reuse, edit=edit):
                self.assertNotEqual(self.verdict(reuse=reuse, edit=edit), 0)

    def test_the_answer_counts_only_in_the_first_attempt(self):
        # A job started again alone still receives the answer that `changes` gave in the first attempt.
        skipped = dict.fromkeys(("secrets", "rust"), "skipped")
        for attempt in ("2", "11", ""):
            with self.subTest(attempt):
                self.assertNotEqual(self.verdict(reuse="true", edit="true", attempt=attempt, **skipped), 0)
                self.assertEqual(self.verdict(edit="true", attempt=attempt), 0)


if __name__ == "__main__":
    unittest.main()
