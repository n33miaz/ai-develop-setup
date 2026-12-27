"""Draft release: the workflow's trigger, job order, permissions and use of the signing key."""

import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from release_draft_testkit import ASSET_NAME, WORKFLOW  # noqa: E402
from workflow_testkit import WORKFLOWS, run_bodies, workflow_jobs, write_grants  # noqa: E402


# Write scopes of each job; every other job has none.
WRITES = {"sign": ["id-token", "attestations"], "draft": ["contents"]}


class DraftWorkflowContractTest(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text(encoding="utf-8")
        self.header, self.jobs = workflow_jobs(WORKFLOW)

    def test_manual_trigger_with_a_tag_and_read_only_default(self):
        on = self.header.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertEqual(re.findall(r"(?m)^  (\w+):", on), ["workflow_dispatch"])
        self.assertIn("      tag:\n", on)
        self.assertIn("permissions:\n  contents: read\n", self.header)
        self.assertEqual(write_grants(self.header), [])

    def test_jobs_and_order(self):
        self.assertEqual(list(self.jobs), ["plan", "preflight", "build", "sign", "draft"])
        for name in ("plan", "preflight"):
            self.assertIn("    if: github.ref == 'refs/heads/develop'\n", self.jobs[name])
        self.assertIn("    needs: [plan, preflight]\n", self.jobs["build"])
        self.assertIn("    needs: [plan, build]\n", self.jobs["sign"])
        self.assertIn("    needs: [plan, sign]\n", self.jobs["draft"])
        self.assertIn("    if: needs.plan.outputs.mode == 'create'\n", self.jobs["draft"])

    def test_build_reuses_the_package_workflow_at_the_planned_commit(self):
        build = self.jobs["build"]
        self.assertIn("    uses: ./.github/workflows/package.yml\n", build)
        self.assertIn("      ref: ${{ needs.plan.outputs.sha }}\n", build)
        self.assertIn("      version: ${{ needs.plan.outputs.version }}\n", build)
        package = (WORKFLOWS / "package.yml").read_text(encoding="utf-8")
        self.assertIn("  workflow_call:\n", package)
        self.assertIn("          ref: ${{ inputs.ref }}\n", package)
        self.assertIn("name: package-windows\n", package)
        self.assertEqual(package.count("          ref: ${{ inputs.ref }}\n"), 2)
        self.assertEqual(package.count("actions/checkout@"), 2)

    def test_plan_resolves_the_commit_before_reading_the_signature_suffix_from_it(self):
        plan_job = self.jobs["plan"]
        self.assertLess(plan_job.index('echo "sha=$sha"'), plan_job.index("tools/release.py draft"))
        self.assertLess(plan_job.index('git show "$sha:defaults/installer.toml"'), plan_job.index("tools/release.py draft"))
        self.assertIn('--installer-config "$installer"', plan_job)

    def test_only_the_sign_job_attests_only_the_draft_job_writes_and_none_of_the_key_or_write_jobs_runs_repository_code(self):
        for name, job in self.jobs.items():
            with self.subTest(job=name):
                self.assertEqual(write_grants(job), WRITES.get(name, []))
        for name in ("preflight", "sign", "draft"):
            job = self.jobs[name]
            with self.subTest(job=name):
                self.assertNotIn("actions/checkout", job)
                self.assertNotRegex(job, r"\bpython")
                self.assertNotIn("tools/", job)
                for action in re.findall(r"(?m)^ +(?:- )?uses: (\S+)", job):
                    self.assertRegex(action, r"^actions/((download|upload)-artifact|attest)@[0-9a-f]{40}$")

    def test_key_reaches_only_the_preflight_and_sign_jobs_of_the_signing_environment(self):
        for name, job in self.jobs.items():
            with self.subTest(job=name):
                holds = name in ("preflight", "sign")
                self.assertEqual("secrets." in job, holds)
                self.assertEqual("    environment: update-signing\n" in job, holds)
        self.assertEqual(re.findall(r"secrets\.(\w+)", self.text), ["UPDATE_SIGNING_KEY"] * 2)
        self.assertNotIn("secrets: inherit", self.text)

    def test_key_jobs_get_only_the_permissions_they_use(self):
        self.assertIn("    permissions: {}\n", self.jobs["preflight"])
        self.assertIn(
            "    permissions:\n      id-token: write\n      attestations: write\n    env:\n", self.jobs["sign"]
        )

    def test_every_signed_asset_is_attested_before_it_leaves_the_sign_job(self):
        self.assertEqual(self.text.count("actions/attest@"), 1)
        sign = self.jobs["sign"]
        attest = sign[sign.index("actions/attest@"):sign.index("actions/upload-artifact@")]
        self.assertIn("          subject-path: assets/*\n", attest)
        self.assertNotIn("if:", attest)
        self.assertNotIn("continue-on-error", sign)
        self.assertLess(sign.index("openssl pkeyutl -verify"), sign.index("actions/attest@"))

    def test_trusted_keys_come_from_the_planned_commit(self):
        self.assertIn("      trusted_keys: ${{ steps.plan.outputs.trusted_keys }}\n", self.jobs["plan"])
        self.assertIn('git show "$sha:defaults/release-keys.toml"', self.jobs["plan"])
        self.assertIn("      TRUSTED_KEYS: ${{ needs.plan.outputs.trusted_keys }}\n", self.jobs["sign"])

    def test_release_is_only_ever_a_draft(self):
        draft = self.jobs["draft"]
        self.assertEqual(draft.count("gh release create"), 1)
        self.assertIn('flags=(--draft --target "$SHA"', draft)
        for publish in ("gh release edit", "--draft=false", "draft=false", "-X PATCH", "--method PATCH", "-X POST"):
            self.assertNotIn(publish, self.text)
        self.assertIn('[ "$found" != "true $expected" ]', draft)

    def test_sign_and_draft_check_asset_names_with_the_pattern_the_planner_is_tested_against(self):
        for name in ("sign", "draft"):
            with self.subTest(job=name):
                self.assertIn(f"name='{ASSET_NAME}'", self.jobs[name])

    def test_no_expression_inside_scripts(self):
        for name, job in self.jobs.items():
            for body in run_bodies(job):
                with self.subTest(job=name):
                    self.assertNotIn("${{", body)


if __name__ == "__main__":
    unittest.main()
