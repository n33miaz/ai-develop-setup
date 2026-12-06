import json
import tempfile
import unittest
from pathlib import Path

import clean_pc_check as check
import clean_pc_e2e as e2e

INSTALL = "ai-develop-setup"
FOLDERS = ["private", "profiles"]
LNK = "ai-develop-setup.lnk"
STEPS = ["install_folder", "folder:private", "folder:profiles", f"shortcut:start_menu:{LNK}"]


class RoundTripTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.base = self.tmp / "profile"
        for name in ("Local", "Roaming", "User"):
            (self.base / name).mkdir(parents=True)
        (self.base / "User" / "doc.txt").write_text("mine")
        self.before = check.snapshot(self.base, [f"Local/{INSTALL}", *e2e.SHORTCUT_SIDE_EFFECTS])
        self.install = self.base / "Local" / INSTALL
        self.lnk = self.base / "Roaming" / e2e.SHORTCUT_DIR / LNK

    def install_all(self, outcomes=None):
        for name in FOLDERS:
            (self.install / name).mkdir(parents=True)
        self.lnk.parent.mkdir(parents=True)
        self.lnk.write_bytes(b"lnk")
        lines = [{"schema_version": 1, "step": s, "outcome": "done", "detail": None} for s in STEPS]
        for record, outcome in zip(lines, outcomes or []):
            record["outcome"] = outcome
        (self.install / e2e.JOURNAL).write_text("\n".join(json.dumps(r) for r in lines), encoding="utf-8")

    def check_install(self):
        return e2e.check_install(self.base / "Local", self.base / "Roaming", INSTALL, FOLDERS, LNK)

    def uninstall_report(self, **overrides):
        items = {
            "folder:private": "preserved",
            "folder:profiles": "preserved",
            f"shortcut:start_menu:{LNK}": "blocked",
            "install_folder": "blocked",
        }
        items.update(overrides)
        return {"items": [{"id": k, "status": v, "target": "x"} for k, v in items.items()]}

    def check_uninstall(self, report=None, exit_code=1, seeds=None):
        return e2e.check_uninstall(
            self.base, report or self.uninstall_report(), exit_code,
            seeds if seeds is not None else self.seeds, self.before, INSTALL, FOLDERS, LNK,
        )

    def test_complete_install_passes(self):
        self.install_all()
        self.assertEqual(self.check_install(), [])

    def test_missing_journal_fails(self):
        self.install_all()
        (self.install / e2e.JOURNAL).unlink()
        self.assertTrue(self.check_install()[0].startswith("journal unreadable"))

    def test_incomplete_or_failed_steps_fail(self):
        self.install_all(["done", "done", "failed", "done"])
        problems = self.check_install()
        self.assertIn("journal step not completed: folder:profiles (failed)", problems)
        self.assertIn("journal step failed: folder:profiles", problems)

    def test_missing_folder_or_shortcut_fails(self):
        self.install_all()
        (self.install / "private").rmdir()
        self.lnk.unlink()
        problems = self.check_install()
        self.assertIn("folder missing after install: private", problems)
        self.assertIn(f"shortcut missing after install: {LNK}", problems)

    def test_seed_writes_one_file_per_folder(self):
        self.install_all()
        seeds = e2e.seed(self.base / "Local", INSTALL, FOLDERS)
        self.assertEqual(sorted(seeds), [f"{INSTALL}/private/{e2e.SEED_NAME}", f"{INSTALL}/profiles/{e2e.SEED_NAME}"])

    def after_uninstall(self):
        """What the current uninstall leaves: the shortcut stays, folders and journal stay."""
        self.install_all()
        self.seeds = e2e.seed(self.base / "Local", INSTALL, FOLDERS)

    def test_expected_uninstall_result_passes(self):
        self.after_uninstall()
        self.assertEqual(self.check_uninstall(), [])

    def test_removed_user_data_fails(self):
        self.after_uninstall()
        (self.install / "profiles" / e2e.SEED_NAME).unlink()
        (self.install / "profiles").rmdir()
        problems = self.check_uninstall()
        self.assertIn("user folder removed: profiles", problems)
        self.assertIn(f"user file changed or removed: {INSTALL}/profiles/{e2e.SEED_NAME}", problems)

    def test_changed_user_data_fails(self):
        self.after_uninstall()
        (self.install / "private" / e2e.SEED_NAME).write_text("other")
        self.assertEqual(
            self.check_uninstall(),
            [f"user file changed or removed: {INSTALL}/private/{e2e.SEED_NAME}"],
        )

    def test_unexpected_status_fails(self):
        self.after_uninstall()
        report = self.uninstall_report(**{"folder:private": "removed", "versions": "blocked"})
        problems = self.check_uninstall(report)
        self.assertIn("user folder not reported as preserved: private (removed)", problems)
        self.assertIn("user folder reported as removed: folder:private", problems)
        self.assertIn("unexpected blocked item: versions", problems)

    def test_exit_code_must_match_the_report(self):
        self.after_uninstall()
        self.assertEqual(self.check_uninstall(exit_code=0), ["exit code 0 does not match the report"])

    def test_leftover_and_outside_changes_fail(self):
        self.after_uninstall()
        (self.install / "current").write_text("1")
        (self.install / "stray.log").write_text("x")
        (self.base / "User" / "doc.txt").write_text("changed")
        (self.base / "Roaming" / "new.txt").write_text("n")
        problems = self.check_uninstall()
        self.assertIn("product file left behind: current", problems)
        self.assertIn("unexpected entry in the install folder: stray.log", problems)
        self.assertIn("changed outside the product: User/doc.txt", problems)
        self.assertIn("added outside the product: Roaming/new.txt", problems)

    def test_cli_round_trip(self):
        self.install_all()
        out = self.tmp / "seeds.json"
        local = str(self.base / "Local")
        self.assertEqual(e2e.main(["seed", "--local", local, "--out", str(out)]), 0)
        self.assertEqual(e2e.main(["check-install", "--local", local, "--roaming", str(self.base / "Roaming")]), 0)
        snap, report = self.tmp / "snap.json", self.tmp / "report.json"
        snap.write_text(json.dumps(self.before))
        report.write_text(json.dumps(self.uninstall_report()))
        args = ["check-uninstall", "--base", str(self.base), "--report", str(report),
                "--seeds", str(out), "--snapshot", str(snap)]
        self.assertEqual(e2e.main([*args, "--exit-code", "1"]), 0)
        self.assertEqual(e2e.main([*args, "--exit-code", "0"]), 1)


if __name__ == "__main__":
    unittest.main()
