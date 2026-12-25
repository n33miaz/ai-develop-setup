import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_testkit import ROOT, WORKFLOWS, workflow_jobs, write_grants  # noqa: E402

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

    def test_no_build_restores_a_rust_cache(self):
        self.assertNotIn("rust-cache", self.text)

    def test_release_build_skips_the_npm_cache(self):
        step = self.step("actions/setup-node")
        self.assertIn("          cache: ${{ %s && 'npm' || '' }}\n" % NOT_A_RELEASE, step)
        self.assertIn("          package-manager-cache: ${{ %s }}\n" % NOT_A_RELEASE, step)

    def test_no_other_step_uses_a_cache(self):
        cached = [step.splitlines()[0] for step in self.steps if "cache" in step]
        self.assertEqual(len(cached), 1, cached)

    def test_reads_no_secret_and_signs_nothing(self):
        self.assertNotRegex(self.text, r"\bsecrets\b")
        self.assertNotIn("SIGNING_KEY", self.text)
        self.assertNotIn("build_package.py sign", self.text)

    def test_never_gets_a_write_permission(self):
        self.assertIn("permissions:\n  contents: read\n", self.header)
        self.assertEqual(write_grants(self.text), [])


class CleanPcWorkflowTest(unittest.TestCase):
    SCRIPT_TESTS = ("test_clean_pc_*.py", "test_update_rehearsal.py", "test_bootstrap.py")

    def setUp(self):
        self.text = (WORKFLOWS / "clean-pc.yml").read_text(encoding="utf-8")
        self.header, self.jobs = workflow_jobs(WORKFLOWS / "clean-pc.yml")
        self.paths = re.findall(r'(?m)^      - "([^"]+)"$', self.header)

    def test_script_tests_run_apart_from_the_build(self):
        self.assertEqual(set(self.jobs), {"clean-pc", "clean-pc-scripts"})
        build, scripts = self.jobs["clean-pc"], self.jobs["clean-pc-scripts"]
        for pattern in self.SCRIPT_TESTS:
            self.assertIn(f"python -B -m unittest discover -s tools -p '{pattern}' -v", scripts)
        self.assertNotIn("unittest", build)
        self.assertIn("cargo build --locked --release", build)
        self.assertNotIn("cargo", scripts)
        self.assertIn("    runs-on: windows-latest\n", scripts)
        self.assertNotRegex(scripts, r"(?m)^    (if|needs|continue-on-error):")

    def test_restores_no_rust_cache(self):
        self.assertNotIn("rust-cache", self.text)

    def test_every_trigger_path_exists(self):
        self.assertTrue(self.paths)
        for path in self.paths:
            self.assertTrue((ROOT / path.removesuffix("/**")).exists(), path)

    def test_packager_used_by_the_rehearsal_triggers_the_workflow(self):
        self.assertIn("tools/package/build_package.py", self.paths)


if __name__ == "__main__":
    unittest.main()
