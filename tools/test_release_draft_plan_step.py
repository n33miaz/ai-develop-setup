"""Draft release: the workflow's plan step and the keys it trusts."""

import base64
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from release_draft_testkit import run_script  # noqa: E402
from workflow_testkit import ROOT  # noqa: E402


@unittest.skipUnless(shutil.which("git"), "needs git")
class PlanStepTest(unittest.TestCase):
    """Runs the plan step in a small repository whose key list changes between the tag and develop."""

    OLD, NEW, REVOKED = (bytes([value]) * 32 for value in (1, 2, 3))

    def setUp(self):
        self.repo = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.repo / "tmp").mkdir()
        for name in ("tools/release.py", "defaults/release.toml", "defaults/installer.toml"):
            (self.repo / name).parent.mkdir(exist_ok=True)
            shutil.copy(ROOT / name, self.repo / name)
        self.git("init", "-q")

    def git(self, *args):
        identity = ("-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false",
                    "-c", "core.hooksPath=none")
        return subprocess.run(["git", *identity, *args], cwd=self.repo, check=True, capture_output=True,
                              encoding="utf-8").stdout.strip()

    def commit(self, trusted, revoked=()):
        lists = [json.dumps([base64.b64encode(key).decode() for key in keys]) for keys in (trusted, revoked)]
        self.commit_text('source = "embedded"\ntrusted = %s\nrevoked = %s\n' % tuple(lists))

    def commit_text(self, text):
        (self.repo / "defaults" / "release-keys.toml").write_text(text, encoding="utf-8")
        self.git("add", "tools", "defaults")
        self.git("commit", "-q", "-m", "x")

    def plan(self):
        env = dict(TAG="v0.1.0", GITHUB_SHA=self.git("rev-parse", "HEAD"), RUNNER_TEMP="tmp", GITHUB_OUTPUT="output")
        result = run_script("plan", self.repo, env)
        output = self.repo / "output"
        lines = output.read_text(encoding="utf-8").splitlines() if output.exists() else []
        return result, dict(line.split("=", 1) for line in lines)

    def test_lists_the_keys_of_the_tag_commit_not_of_develop(self):
        self.commit([self.OLD])
        self.git("tag", "v0.1.0")
        tagged = self.git("rev-parse", "HEAD")
        self.commit([self.NEW])
        result, outputs = self.plan()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((outputs["sha"], outputs["trusted_keys"]), (tagged, self.OLD.hex()))

    def test_lists_every_trusted_key_and_no_revoked_one(self):
        self.commit([self.OLD, self.NEW], [self.REVOKED])
        result, outputs = self.plan()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs["trusted_keys"], f"{self.OLD.hex()} {self.NEW.hex()}")

    def test_unusable_key_list_stops_the_plan(self):
        for name, text in (
            ("empty", "trusted = []\nrevoked = []\n"),
            ("missing", "revoked = []\n"),
            ("short key", 'trusted = ["AAAA"]\nrevoked = []\n'),
            ("not base64", 'trusted = ["%s"]\nrevoked = []\n' % ("!" * 44)),
            ("trusted and revoked", 'trusted = ["{0}"]\nrevoked = ["{0}"]\n'.format(
                base64.b64encode(self.OLD).decode())),
            ("not toml", "trusted ="),
        ):
            with self.subTest(case=name):
                self.commit_text(text)
                result, outputs = self.plan()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("::error::", result.stdout)
                self.assertNotIn("trusted_keys", outputs)


if __name__ == "__main__":
    unittest.main()
