"""Run the CI path filter step: pushes to develop select every job, other events follow the diff."""

import os
import re
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

from test_dependabot_coauthor import ROOT, WORKFLOWS, bash_path, run_bodies, workflow_jobs

BEFORE = "1" * 40
AFTER = "2" * 40
BASE = "3" * 40
HEAD = "4" * 40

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

    def test_installer_defaults_select_only_the_launcher_job(self):
        selected, _ = self.run_filter("pull_request", "refs/pull/1/merge", files="defaults/installer.toml")
        self.assertEqual(selected["launcher"], "true")
        self.assertEqual({k for k, v in selected.items() if v == "true"}, {"launcher"}, selected)

    def test_instruction_drift_defaults_select_core_dependents(self):
        selected, _ = self.run_filter("pull_request", "refs/pull/1/merge", files="defaults/instructions-drift.toml")
        self.assertEqual(
            {k for k, v in selected.items() if v == "true"}, {"shell", "pty", "fs", "storage", "vault"}, selected,
        )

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


if __name__ == "__main__":
    unittest.main()
