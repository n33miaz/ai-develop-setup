"""Run the wrapper that takes the elevation away from a test, with spaces and accents in its work folder."""

import os
import shutil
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
            return self.run_wrapper(WRAPPER, probe.relative_to(ROOT), work)

    def run_wrapper(self, wrapper, script, work):
        result = subprocess.run(
            [
                "powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(wrapper),
                "-Script", str(script), "-LastLine", LAST_LINE, "-TimeoutSeconds", "60",
            ],
            env={**os.environ, "RUNNER_TEMP": str(work)}, capture_output=True, encoding="utf-8", errors="replace",
            timeout=120,
        )
        return result.returncode, result.stdout + result.stderr

    def test_the_script_runs_with_any_work_folder(self):
        for folder in ("plain", "with space", "with space & (more)", "\u00e7\u00e3o \u65e5\u672c"):
            with self.subTest(folder):
                code, output = self.run_probe(f"Write-Output '{LAST_LINE}'\n", folder)
                self.assertEqual(code, 0, output)
                self.assertIn(LAST_LINE, output)

    def test_a_failed_script_fails_with_a_space_in_the_work_folder(self):
        code, output = self.run_probe(f"Write-Output '{LAST_LINE}'\nexit 7\n", "with space")
        self.assertNotEqual(code, 0, output)
        self.assertIn("terminou com o codigo 7", output)

    def test_a_path_with_a_percent_sign_is_refused_before_any_folder_is_made(self):
        scratch = ROOT / ".test-tmp"
        scratch.mkdir(exist_ok=True)
        for folder in ("100%", "%OS%"):
            for place in ("root", "work", "script"):
                with self.subTest(folder, place=place), tempfile.TemporaryDirectory(prefix="percent-", dir=scratch) as base:
                    names = {"root": "root", "work": "work", "script": "script", place: folder}
                    root, work = Path(base) / "a" / names["root"], Path(base) / "b" / names["work"]
                    wrapper = root / ".github" / "scripts" / WRAPPER.name
                    probe = root / names["script"] / "probe.ps1"
                    for made in (wrapper.parent, probe.parent, work):
                        made.mkdir(parents=True)
                    shutil.copy(WRAPPER, wrapper)
                    probe.write_text(f"Write-Output '{LAST_LINE}'\n", encoding="ascii")
                    before = sorted(Path(base).rglob("*"))
                    code, output = self.run_wrapper(wrapper, probe.relative_to(root), work)
                    self.assertNotEqual(code, 0, output)
                    # PowerShell breaks an error message at the width of the console.
                    message = "".join(output.split())
                    named = {"root": root, "work": work, "script": probe}[place]
                    self.assertIn("".join(str(named).split()), message)
                    self.assertIn("temocaractere%", message)
                    self.assertEqual(sorted(Path(base).rglob("*")), before)


if __name__ == "__main__":
    unittest.main()
