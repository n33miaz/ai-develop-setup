"""Run the wrapper that takes the elevation away from a test, with a space in the path of its work folder."""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from workflow_testkit import ROOT

WRAPPER = ROOT / ".github" / "scripts" / "run-unelevated.ps1"
LAST_LINE = "The probe reached its end."


@unittest.skipUnless(os.name == "nt", "requires Windows PowerShell and runas")
class RunUnelevatedTest(unittest.TestCase):
    def run_probe(self, script, folder):
        """Exit code and output of the wrapper around a probe script, with `folder` as the name of RUNNER_TEMP."""
        scratch = ROOT / ".test-tmp"
        scratch.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="unelevated-", dir=scratch, ignore_cleanup_errors=True) as base:
            work = Path(base) / folder
            work.mkdir()
            probe = work / "probe.ps1"
            probe.write_text(script, encoding="ascii")
            result = subprocess.run(
                [
                    "powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(WRAPPER),
                    "-Script", str(probe.relative_to(ROOT)), "-LastLine", LAST_LINE, "-TimeoutSeconds", "60",
                ],
                env={**os.environ, "RUNNER_TEMP": str(work)}, capture_output=True, encoding="utf-8", errors="replace",
                timeout=120,
            )
        return result.returncode, result.stdout + result.stderr

    def test_the_script_runs_with_any_work_folder(self):
        for folder in ("plain", "with space", "with space & (more)"):
            with self.subTest(folder):
                code, output = self.run_probe(f"Write-Output '{LAST_LINE}'\n", folder)
                self.assertEqual(code, 0, output)
                self.assertIn(LAST_LINE, output)

    def test_a_failed_script_fails_with_a_space_in_the_work_folder(self):
        code, output = self.run_probe(f"Write-Output '{LAST_LINE}'\nexit 7\n", "with space")
        self.assertNotEqual(code, 0, output)
        self.assertIn("terminou com o codigo 7", output)


if __name__ == "__main__":
    unittest.main()
