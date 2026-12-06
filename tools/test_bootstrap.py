from __future__ import annotations

import hashlib
import os
import re
import shutil
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "tools" / "bootstrap.ps1"
DEFAULTS = ROOT / "defaults" / "installer.toml"
SHELL = shutil.which("pwsh") or shutil.which("powershell")
VERSION = "0.1.0-dev.1"


def snapshot(base: Path) -> dict[str, bytes | None]:
    return {
        str(p.relative_to(base)): (p.read_bytes() if p.is_file() else None)
        for p in sorted(base.rglob("*"))
    }


@unittest.skipUnless(os.name == "nt" and SHELL, "needs Windows and PowerShell")
class BootstrapTests(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.source = self.base / "source"
        (self.source / "prerelease").mkdir(parents=True)
        self.key = self.base / "keys" / "update-signing.pub"
        self.key.parent.mkdir()
        self.key.write_bytes(b"a-public-key-line\n")
        self.work = self.base / "work"
        self.work.mkdir()
        self.target = self.work / "prepared"
        self.make_assets({"ads-launcher.exe": b"launcher", "bin/daemon.exe": b"daemon"})

    def make_assets(self, files: dict[str, bytes], zinfo=None) -> None:
        folder = self.source / "prerelease"
        with zipfile.ZipFile(folder / f"ads-{VERSION}.zip", "w") as archive:
            for name, data in files.items():
                archive.writestr(name, data)
            for info, data in zinfo or []:
                archive.writestr(info, data)
        (folder / f"ads-{VERSION}.update.json").write_text("{}")
        (folder / f"ads-{VERSION}.update.json.sig").write_text("c2ln")

    def run_script(self, *, target=None, mode="download", source=None, config=None, key=None):
        args = [
            SHELL, "-NoProfile", "-NonInteractive", "-File", str(SCRIPT),
            "-Version", VERSION,
            "-Target", str(self.target if target is None else target),
            "-PublicKey", str(self.key if key is None else key),
            "-Source", str(self.source if source is None else source),
            "-Mode", mode,
        ]
        if config:
            args += ["-Config", str(config)]
        return subprocess.run(args, capture_output=True, text=True, timeout=120)

    def assert_refused(self, result, reason: str) -> None:
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("bootstrap blocked", result.stdout + result.stderr)
        self.assertIn(reason, result.stdout + result.stderr)

    def config_with(self, **overrides) -> Path:
        text = DEFAULTS.read_text(encoding="utf-8")
        for key, value in overrides.items():
            text, count = re.subn(rf"(?m)^{key} = .*$", f"{key} = {value}", text)
            self.assertEqual(count, 1, key)
        path = self.base / "config.toml"
        path.write_text(text, encoding="utf-8")
        return path

    def test_downloads_extracts_and_prints_the_key_hash(self) -> None:
        before = snapshot(self.base)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        digest = hashlib.sha256(self.key.read_bytes()).hexdigest()
        self.assertIn(f"public key sha256: {digest}", result.stdout)
        names = sorted(p.name for p in self.target.iterdir())
        self.assertEqual(names, [f"ads-{VERSION}", f"ads-{VERSION}.update.json",
                                 f"ads-{VERSION}.update.json.sig", f"ads-{VERSION}.zip"])
        self.assertEqual((self.target / f"ads-{VERSION}" / "bin" / "daemon.exe").read_bytes(), b"daemon")
        after = snapshot(self.base)
        added = {k for k in after if k not in before}
        self.assertTrue(all(k.startswith(str(self.target.relative_to(self.base))) for k in added), added)
        self.assertEqual({k: v for k, v in before.items()}, {k: after[k] for k in before})

    def test_check_mode_writes_nothing(self) -> None:
        before = snapshot(self.base)
        result = self.run_script(mode="check")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("nothing was written", result.stdout)
        self.assertEqual(snapshot(self.base), before)
        self.assertFalse(self.target.exists())

    def test_check_mode_is_the_default_in_the_config(self) -> None:
        args = [SHELL, "-NoProfile", "-File", str(SCRIPT), "-Version", VERSION, "-Target", str(self.target),
                "-PublicKey", str(self.key), "-Source", str(self.source)]
        result = subprocess.run(args, capture_output=True, text=True, timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.target.exists())

    def test_check_mode_reports_a_missing_asset(self) -> None:
        (self.source / "prerelease" / f"ads-{VERSION}.update.json.sig").unlink()
        self.assert_refused(self.run_script(mode="check"), "asset not found")

    def test_refuses_a_non_empty_target(self) -> None:
        self.target.mkdir()
        (self.target / "keep.txt").write_text("mine")
        before = snapshot(self.base)
        self.assert_refused(self.run_script(), "not empty")
        self.assertEqual(snapshot(self.base), before)

    def test_accepts_an_existing_empty_target(self) -> None:
        self.target.mkdir()
        self.assertEqual(self.run_script().returncode, 0)

    def test_refuses_unsafe_target_paths(self) -> None:
        before = snapshot(self.base)
        for target in (
            "relative\\folder",
            str(self.work) + "\\..\\escape",
            "C:\\",
            "\\\\server\\share\\folder",
            str(self.work / "missing-parent" / "child"),
            str(self.work) + "\\bad|name",
        ):
            with self.subTest(target=target):
                result = self.run_script(target=target)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("bootstrap blocked", result.stdout + result.stderr)
        self.assertEqual(snapshot(self.base), before)

    def test_refuses_a_target_behind_a_junction(self) -> None:
        real = self.base / "real"
        real.mkdir()
        link = self.work / "link"
        made = subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(real)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a junction here")
        self.assert_refused(self.run_script(target=link / "inner"), "link")
        self.assert_refused(self.run_script(target=link), "link")
        self.assertEqual(list(real.iterdir()), [])

    def test_refuses_a_linked_source_asset(self) -> None:
        asset = self.source / "prerelease" / f"ads-{VERSION}.update.json"
        asset.unlink()
        outside = self.base / "outside.json"
        outside.write_text("{}")
        made = subprocess.run(["cmd", "/c", "mklink", str(asset), str(outside)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a symbolic link here")
        self.assert_refused(self.run_script(mode="check"), "link")

    def test_refuses_unsafe_archive_entries(self) -> None:
        link = zipfile.ZipInfo("shortcut")
        link.external_attr = 0o120777 << 16
        reparse = zipfile.ZipInfo("reparse")
        reparse.external_attr = 0x400
        cases = {
            "parent traversal": ({"..\\evil.txt": b"x"}, None),
            "parent segment": ({"a/../../evil.txt": b"x"}, "unsafe entry name"),
            "absolute": ({"/abs.txt": b"x"}, "unsafe entry name"),
            "drive": ({"C:/abs.txt": b"x"}, "unsafe entry name"),
            "reserved": ({"nul.txt": b"x"}, "reserved name"),
            "symlink": ({}, "link or special"),
            "reparse": ({}, "reparse point"),
        }
        for label, (files, reason) in cases.items():
            with self.subTest(label):
                extra = [(link, b"target")] if label == "symlink" else [(reparse, b"x")] if label == "reparse" else None
                self.make_assets(files, extra)
                target = self.work / f"t-{label.replace(' ', '-')}"
                result = self.run_script(target=target)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("bootstrap blocked", result.stdout + result.stderr)
                if reason:
                    self.assertIn(reason, result.stdout + result.stderr)
                self.assertFalse((target / f"ads-{VERSION}").exists())
                self.assertFalse((self.work / "evil.txt").exists())
                self.assertFalse((self.base / "evil.txt").exists())

    def test_refuses_duplicate_entries(self) -> None:
        self.make_assets({"a.txt": b"1"}, [(zipfile.ZipInfo("A.TXT"), b"2")])
        self.assert_refused(self.run_script(), "duplicate entry")

    def test_refuses_an_archive_over_the_limits(self) -> None:
        config = self.config_with(bootstrap_max_entries=1)
        self.assert_refused(self.run_script(config=config), "too many entries")
        config = self.config_with(bootstrap_max_extracted_bytes=4)
        self.assert_refused(self.run_script(target=self.work / "second", config=config), "extraction limit")
        config = self.config_with(bootstrap_max_asset_bytes=4)
        self.assert_refused(self.run_script(target=self.work / "third", config=config), "unexpected size")

    def test_refuses_insecure_or_missing_inputs(self) -> None:
        self.assert_refused(self.run_script(source="http://example.invalid/releases"), "https or a local folder")
        self.assert_refused(self.run_script(source=self.base / "nowhere"), "source folder not found")
        self.assert_refused(self.run_script(key=self.base / "no-key.pub"), "public key file not found")
        self.assertFalse(self.target.exists())

    def test_refuses_a_bad_version(self) -> None:
        args = [SHELL, "-NoProfile", "-File", str(SCRIPT), "-Version", "..\\x", "-Target", str(self.target),
                "-PublicKey", str(self.key), "-Source", str(self.source), "-Mode", "check"]
        result = subprocess.run(args, capture_output=True, text=True, timeout=120)
        self.assert_refused(result, "unsafe characters")

    def test_no_source_configured_refuses(self) -> None:
        args = [SHELL, "-NoProfile", "-File", str(SCRIPT), "-Version", VERSION, "-Target", str(self.target),
                "-PublicKey", str(self.key), "-Mode", "check"]
        result = subprocess.run(args, capture_output=True, text=True, timeout=120)
        self.assert_refused(result, "no source configured")


class BootstrapDefaultsTests(unittest.TestCase):
    def test_every_bootstrap_key_has_a_default_and_an_explanation(self) -> None:
        lines = DEFAULTS.read_text(encoding="utf-8").splitlines()
        for key in ("bootstrap_source", "bootstrap_mode", "bootstrap_max_asset_bytes",
                    "bootstrap_max_entries", "bootstrap_max_extracted_bytes"):
            index = next(i for i, line in enumerate(lines) if line.startswith(f"{key} = "))
            self.assertTrue(lines[index - 1].startswith("#") or lines[index - 2].startswith("#"), key)
        self.assertIn('bootstrap_mode = "check"', lines)


if __name__ == "__main__":
    unittest.main()
