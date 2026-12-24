import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_testkit import WORKFLOWS, workflow_jobs, write_grants  # noqa: E402

WORKFLOW = WORKFLOWS / "package.yml"
NOT_A_RELEASE = "inputs.ref == '' && inputs.version == ''"


def steps(job):
    return re.split(r"(?m)^      - ", job)[1:]


class PackageWorkflowTest(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text(encoding="utf-8")
        self.header, self.jobs = workflow_jobs(WORKFLOW)
        self.steps = [step for job in self.jobs.values() for step in steps(job)]

    def step(self, action):
        [found] = [step for step in self.steps if f"uses: {action}@" in step]
        return found

    def test_release_build_skips_the_shared_rust_cache(self):
        self.assertIn("        if: ${{ %s }}\n" % NOT_A_RELEASE, self.step("Swatinem/rust-cache"))

    def test_release_build_skips_the_npm_cache(self):
        step = self.step("actions/setup-node")
        self.assertIn("          cache: ${{ %s && 'npm' || '' }}\n" % NOT_A_RELEASE, step)
        self.assertIn("          package-manager-cache: ${{ %s }}\n" % NOT_A_RELEASE, step)

    def test_no_other_step_uses_a_cache(self):
        cached = [step.splitlines()[0] for step in self.steps if "cache" in step]
        self.assertEqual(len(cached), 2, cached)

    def test_reads_no_secret_and_signs_nothing(self):
        self.assertNotRegex(self.text, r"\bsecrets\b")
        self.assertNotIn("SIGNING_KEY", self.text)
        self.assertNotIn("build_package.py sign", self.text)

    def test_never_gets_a_write_permission(self):
        self.assertIn("permissions:\n  contents: read\n", self.header)
        self.assertEqual(write_grants(self.text), [])


if __name__ == "__main__":
    unittest.main()
