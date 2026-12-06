import hashlib
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

import update_rehearsal as rehearsal

# A stand-in launcher: checks the package against its update manifest, copies it into
# versions/<build> and swaps `current`. BEHAVIOR changes one thing to break the contract.
STUB = r'''
import hashlib, json, os, shutil, sys
from pathlib import Path

behavior = os.environ.get("STUB_BEHAVIOR", "")
args = sys.argv[1:]
package = Path(args[args.index("--package") + 1])
manifest = json.loads(package.with_name(package.name + ".update.json").read_text())
for item in manifest["files"]:
    data = (package / item["path"]).read_bytes()
    if "sha256:" + hashlib.sha256(data).hexdigest() != item["sha256"]:
        print("package blocked", file=sys.stderr)
        sys.exit(1 if behavior != "accept-tampered" else 0)

product = Path(os.environ["LOCALAPPDATA"]) / "ai-develop-setup"
target = product / "versions" / manifest["build"]
if behavior == "noop":
    sys.exit(0)
if not target.exists():
    shutil.copytree(package, target)
    if behavior == "touch-user-file":
        Path(os.environ["APPDATA"], "Tool").mkdir(exist_ok=True)
        Path(os.environ["APPDATA"], "Tool", "settings.ini").write_text("a=2")
    if behavior == "edit-old" and (product / "current").exists():
        (product / "versions" / (product / "current").read_text() / "old.txt").write_text("edited")
(product / "current").write_text(manifest["build"])
'''


class UpdateRehearsalTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.stub = self.root / "stub_launcher.py"
        self.stub.write_text(STUB, encoding="utf-8")

    def run_with(self, behavior=""):
        os.environ["STUB_BEHAVIOR"] = behavior
        self.addCleanup(os.environ.pop, "STUB_BEHAVIOR", None)
        work = self.root / ("work-" + (behavior or "ok"))
        return rehearsal.main(["--launcher", sys.executable, "--launcher-arg", str(self.stub), "--work", str(work)])

    def test_contract_following_launcher_passes(self):
        self.assertEqual(self.run_with(), 0)

    def test_launcher_that_installs_nothing_fails(self):
        self.assertEqual(self.run_with("noop"), 1)

    def test_launcher_that_accepts_a_tampered_package_fails(self):
        self.assertEqual(self.run_with("accept-tampered"), 1)

    def test_update_that_changes_a_file_outside_the_product_fails(self):
        self.assertEqual(self.run_with("touch-user-file"), 1)

    def test_update_that_changes_the_previous_version_fails(self):
        self.assertEqual(self.run_with("edit-old"), 1)

    def test_work_folder_must_be_empty(self):
        work = self.root / "busy"
        work.mkdir()
        (work / "x").write_text("x")
        code = rehearsal.main(["--launcher", sys.executable, "--launcher-arg", str(self.stub), "--work", str(work)])
        self.assertEqual(code, 1)
        self.assertEqual([path.name for path in work.iterdir()], ["x"])

    def test_missing_launcher_fails_instead_of_raising(self):
        self.assertEqual(rehearsal.main(["--launcher", str(self.root / "missing.exe"), "--work", str(self.root / "w")]), 1)

    def test_packages_differ_by_build_and_content(self):
        self.assertNotEqual(rehearsal.build_id(rehearsal.FIRST), rehearsal.build_id(rehearsal.SECOND))
        work = self.root / "pk"
        first = rehearsal.make_package(work, rehearsal.FIRST)
        second = rehearsal.make_package(work, rehearsal.SECOND)
        self.assertTrue((first / "old.txt").is_file() and not (second / "old.txt").exists())
        self.assertTrue((second / "new.txt").is_file() and not (first / "new.txt").exists())
        manifest = json.loads(first.with_name(first.name + ".update.json").read_text())
        self.assertEqual(manifest["build"], rehearsal.build_id(rehearsal.FIRST))
        digest = hashlib.sha256((first / "bin/tool.dat").read_bytes()).hexdigest()
        self.assertIn({"path": "bin/tool.dat", "sha256": "sha256:" + digest}, manifest["files"])


@unittest.skipUnless(os.environ.get("ADS_LAUNCHER_EXE"), "set ADS_LAUNCHER_EXE to run against the real launcher")
class RealLauncherTest(unittest.TestCase):
    def test_install_then_update(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(rehearsal.main(["--launcher", os.environ["ADS_LAUNCHER_EXE"], "--work", str(Path(tmp) / "w")]), 0)


if __name__ == "__main__":
    unittest.main()
