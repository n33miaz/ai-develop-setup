import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import clean_pc_check as check

PRODUCT = "Local/ads"
FILES = (f"{PRODUCT}/bin/ads-launcher.exe", f"{PRODUCT}/current")


def build(base):
    """A fixture profile: a product folder plus files that must never change."""
    for name, text in {
        FILES[0]: "binary",
        FILES[1]: "1",
        "Local/other/keep.txt": "keep",
        "Roaming/settings.ini": "a=1",
    }.items():
        path = base / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


def uninstall(base):
    """What a correct uninstaller does to the fixture: remove file by file, then the folders."""
    for name in FILES:
        (base / name).unlink()
    (base / PRODUCT / "bin").rmdir()
    (base / PRODUCT).rmdir()


class CleanPcCheckTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name) / "profile"
        self.base.mkdir()
        build(self.base)
        self.before = check.snapshot(self.base, [PRODUCT])

    def verify(self):
        return check.verify(self.base, [PRODUCT], self.before)

    def test_snapshot_ignores_the_product_folder(self):
        self.assertIn("Roaming/settings.ini", self.before)
        self.assertFalse([name for name in self.before if name.startswith(PRODUCT)])

    def test_untouched_install_is_reported_as_left_behind(self):
        self.assertIn(f"product file left behind: {FILES[0]}", self.verify())

    def test_clean_uninstall_passes(self):
        uninstall(self.base)
        self.assertEqual(self.verify(), [])

    def test_left_behind_file_fails(self):
        uninstall(self.base)
        (self.base / PRODUCT / "bin").mkdir(parents=True)
        (self.base / PRODUCT / "bin" / "log.txt").write_text("x")
        self.assertIn(f"product file left behind: {PRODUCT}/bin/log.txt", self.verify())

    def test_left_behind_empty_folder_fails(self):
        uninstall(self.base)
        (self.base / PRODUCT).mkdir()
        self.assertEqual(self.verify(), [f"product file left behind: {PRODUCT}"])

    def test_change_outside_the_product_fails(self):
        uninstall(self.base)
        (self.base / "Roaming/settings.ini").write_text("a=2")
        (self.base / "Roaming/new.txt").write_text("n")
        (self.base / "Local/other/keep.txt").unlink()
        self.assertEqual(
            sorted(self.verify()),
            [
                "added outside the product: Roaming/new.txt",
                "changed outside the product: Roaming/settings.ini",
                "removed outside the product: Local/other/keep.txt",
            ],
        )

    def test_new_folder_outside_the_product_fails(self):
        uninstall(self.base)
        (self.base / "Roaming/shortcuts").mkdir()
        self.assertEqual(self.verify(), ["added outside the product: Roaming/shortcuts"])

    def test_product_folder_cannot_escape_the_base(self):
        for bad in ("..", "../x", ".", "Local/../.."):
            with self.subTest(bad), self.assertRaises(ValueError):
                check.snapshot(self.base, [bad])

    def test_cli_round_trip(self):
        out = Path(self.tmp.name) / "snapshot.json"
        args = ["--base", str(self.base), "--product", PRODUCT]
        self.assertEqual(check.main(["snapshot", *args, "--out", str(out)]), 0)
        self.assertEqual(check.main(["verify", *args, "--snapshot", str(out)]), 1)
        uninstall(self.base)
        self.assertEqual(check.main(["verify", *args, "--snapshot", str(out)]), 0)


class ScanTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name) / "profile"
        self.base.mkdir()
        build(self.base)

    def test_unlistable_folder_fails_the_scan(self):
        locked = os.path.normcase(str(self.base / "Roaming"))
        real = os.scandir

        def scandir(path="."):
            if os.path.normcase(str(path)) == locked:
                raise PermissionError("denied")
            return real(path)

        with mock.patch("os.scandir", scandir):
            with self.assertRaises(OSError):
                check.snapshot(self.base, [PRODUCT])

    def test_missing_base_fails_the_scan(self):
        with self.assertRaises(OSError):
            check.snapshot(self.base / "missing", ["x"])

    def test_unreadable_product_file_does_not_break_the_snapshot(self):
        real = check.digest

        def digest(path):
            if PRODUCT in Path(path).as_posix():
                raise PermissionError("denied")
            return real(path)

        with mock.patch.object(check, "digest", digest):
            self.assertIn("Roaming/settings.ini", check.snapshot(self.base, [PRODUCT]))


def stub(code, out):
    return lambda launcher, *args: (code, out)


class PowershellCheckTest(unittest.TestCase):
    def test_ready_and_not_found_pass(self):
        for status in ("ready", "not_found"):
            with self.subTest(status):
                ok, message = check.powershell_check("l", stub(0, json.dumps({"status": status})))
                self.assertTrue(ok)
                self.assertIn(status, message)

    def test_store_alias_only_fails_and_points_to_the_docs(self):
        ok, message = check.powershell_check("l", stub(1, '{"status": "store_alias_only"}'))
        self.assertFalse(ok)
        self.assertIn("docs/tools.md", message)

    def test_malformed_output_fails(self):
        for out in ("", "not json", "[]", '{"status": 3}', '{"status": "other"}'):
            with self.subTest(out):
                self.assertFalse(check.powershell_check("l", stub(0, out))[0])

    def test_launcher_that_cannot_run_fails(self):
        def runner(launcher, *args):
            raise FileNotFoundError(launcher)

        ok, message = check.powershell_check("missing", runner)
        self.assertFalse(ok)
        self.assertIn("could not run", message)

    def test_runner_receives_only_the_check_flag(self):
        seen = []

        def runner(launcher, *args):
            seen.append((launcher, args))
            return 0, '{"status": "ready"}'

        check.powershell_check("l", runner)
        self.assertEqual(seen, [("l", ("--powershell-check",))])

    def test_cli_exit_codes(self):
        with mock.patch.object(check, "run_launcher", stub(0, '{"status": "ready"}')):
            self.assertEqual(check.main(["powershell-check", "--launcher", "l"]), 0)
        with mock.patch.object(check, "run_launcher", stub(1, '{"status": "store_alias_only"}')):
            self.assertEqual(check.main(["powershell-check", "--launcher", "l"]), 1)


if __name__ == "__main__":
    unittest.main()
