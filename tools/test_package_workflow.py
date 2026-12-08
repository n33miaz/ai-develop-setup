import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_testkit import WORKFLOWS, bash_path, run_bodies, workflow_jobs  # noqa: E402

STEP_NAME = "Assinar o manifesto de atualização"
SECRET = "MANIFEST_SIGNING_KEY"
FAKE_KEY = "FAKE-KEY-MATERIAL-0123456789"

STUB = r"""import os, sys
with open(os.environ["STUB_LOG"], "a", encoding="utf-8") as log:
    log.write(" ".join(sys.argv[1:]) + "\n")
    key_file = sys.argv[sys.argv.index("--private-key") + 1]
    log.write(open(key_file, encoding="utf-8").read())
    log.write("KEYFILE " + key_file + "\n")
"""


def sign_step():
    text = (WORKFLOWS / "package.yml").read_text(encoding="utf-8")
    _, jobs = workflow_jobs(WORKFLOWS / "package.yml")
    body = jobs["package-windows"]
    start = body.index("      - name: " + STEP_NAME)
    end = body.index("\n      - ", start + 1)
    return text, body, body[start:end]


class SignStepTest(unittest.TestCase):
    def test_secret_is_only_passed_through_the_step_environment(self):
        text, _, step = sign_step()
        self.assertEqual(text.count("secrets." + SECRET), 1)
        self.assertIn("%s: ${{ secrets.%s }}" % (SECRET, SECRET), step)
        self.assertNotIn("${{ secrets", "\n".join(run_bodies(step)))
        self.assertNotIn("if: ${{ secrets", text)

    def test_step_runs_before_the_upload_and_never_traces_commands(self):
        _, body, step = sign_step()
        self.assertLess(body.index(STEP_NAME), body.index("upload-artifact"))
        script = "\n".join(run_bodies(step))
        self.assertNotIn("set -x", script)
        self.assertNotIn("xtrace", script)
        for line in script.splitlines():
            if line.lstrip().startswith("echo"):
                self.assertNotIn("$" + SECRET, line)
                self.assertNotIn("${" + SECRET, line)
        self.assertNotRegex(script, r"--key[ =]\S*\$\{?MANIFEST_SIGNING_KEY")

    def run_step(self, secret):
        _, _, step = sign_step()
        script = "\n".join(run_bodies(step))
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            (root / "tools" / "package").mkdir(parents=True)
            (root / "tools" / "package" / "build_package.py").write_text(STUB, encoding="utf-8")
            temp = root / "runner"
            (temp / "package-windows").mkdir(parents=True)
            (temp / "package-windows" / "ads-1.update.json").write_text("{}", encoding="utf-8")
            log = root / "stub.log"
            env = dict(os.environ, RUNNER_TEMP=temp.as_posix(), STUB_LOG=log.as_posix())
            env.pop(SECRET, None)
            if secret is not None:
                env[SECRET] = secret
            result = subprocess.run(
                [bash_path(), "-c", script], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", check=False
            )
            called = log.read_text(encoding="utf-8") if log.exists() else ""
            leftovers = [p.name for p in temp.iterdir() if p.name.startswith("signing-key")]
            return result, called, leftovers

    def test_skipped_without_the_secret(self):
        for value in (None, ""):
            result, called, leftovers = self.run_step(value)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("pulada", result.stdout)
            self.assertEqual(called, "")
            self.assertEqual(leftovers, [])

    def test_signs_with_the_secret_and_never_logs_it(self):
        result, called, leftovers = self.run_step(FAKE_KEY)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(called.startswith("sign --manifest "), called)
        self.assertIn("ads-1.update.json", called)
        self.assertIn(FAKE_KEY, called)
        first_line = called.splitlines()[0]
        self.assertNotIn(FAKE_KEY, first_line)
        self.assertNotIn(FAKE_KEY, result.stdout)
        self.assertNotIn(FAKE_KEY, result.stderr)
        self.assertEqual(leftovers, [])


if __name__ == "__main__":
    unittest.main()
