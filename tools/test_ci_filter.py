"""Run the CI path filter step: pushes to develop select every job, other events follow the diff."""

import os
import re
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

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
            "crates/private-dir/src/lib.rs": {"shell", "pty", "storage", "launcher"},
            "crates/launcher/src/lib.rs": {"shell", "launcher"},
            "crates/shell/src/lib.rs": {"shell"},
            "crates/e2e/src/lib.rs": {"shell"},
            "crates/adapters/api/src/lib.rs": {"shell", "pty"},
            "crates/adapters/fs/src/lib.rs": {"shell", "pty", "fs"},
            "crates/adapters/vault/src/lib.rs": {"shell", "pty", "storage", "vault"},
            "crates/adapters/claude/src/lib.rs": {"shell", "pty", "storage", "vault"},
            "crates/adapters/codex/src/lib.rs": {"shell", "pty", "storage", "vault"},
            "crates/adapters/antigravity/src/lib.rs": {"shell", "pty", "vault"},
            "crates/adapters/memory-import/src/lib.rs": {"storage"},
            "ui/src/main.ts": {"shell", "ui"},
            "tools/smoke_desktop.py": {"shell"},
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


if __name__ == "__main__":
    unittest.main()
