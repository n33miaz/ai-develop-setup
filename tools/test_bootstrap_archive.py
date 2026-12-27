"""Tests of `bootstrap.ps1`: the checks on the archive directory and entry names before extraction."""
from __future__ import annotations

import struct
import unittest
import zipfile
from pathlib import Path

from bootstrap_testkit import VERSION, BootstrapCase


class BootstrapTests(BootstrapCase):
    def zip_with_entries(self, count: int, declared: int | None = None) -> Path:
        path = self.base / "many.zip"
        with zipfile.ZipFile(path, "w") as archive:
            for i in range(count):
                archive.writestr(f"f{i}", b"")
        if declared is not None:
            raw = path.read_bytes()
            end = raw.rfind(b"PK\x05\x06")
            raw = raw[:end + 8] + struct.pack("<HH", declared, declared) + raw[end + 12:]
            path.write_bytes(raw)
        return path

    def test_refuses_unsafe_archive_entries(self) -> None:
        link = zipfile.ZipInfo("shortcut")
        link.external_attr = 0o120777 << 16
        reparse = zipfile.ZipInfo("reparse")
        reparse.external_attr = 0x400
        cases = {
            "backslash traversal": ({"ads-launcher.exe": b"launcher", "..#evil.txt": b"x"}, "unsafe entry name: ..\\evil.txt"),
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
                if label == "backslash traversal":
                    self.patch_zip(lambda raw: raw.replace(b"..#evil.txt", b"..\\evil.txt"))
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

    def test_refuses_an_archive_directory_over_the_limit_before_opening_it(self) -> None:
        config = self.config_with(bootstrap_max_entries=2)

        def claim_entries(raw: bytes) -> bytes:
            end = raw.rfind(b"PK\x05\x06")
            return raw[:end + 10] + struct.pack("<H", 500) + raw[end + 12:]

        self.patch_zip(claim_entries)
        self.assert_refused(self.run_script(config=config), "too many entries")
        self.assertFalse((self.target / f"ads-{VERSION}").exists())

        self.make_assets({"ads-launcher.exe": b"launcher", "bin/daemon.exe": b"daemon"})

        def claim_size(raw: bytes) -> bytes:
            end = raw.rfind(b"PK\x05\x06")
            return raw[:end + 12] + struct.pack("<I", 50_000_000) + raw[end + 16:]

        self.patch_zip(claim_size)
        self.assert_refused(self.run_script(target=self.work / "second", config=config), "too many entries")

    def test_refuses_reserved_names_the_launcher_refuses(self) -> None:
        for name in ("NUL .txt", "COM" + chr(0xb9) + ".log", "con", "a/Lpt3.txt"):
            with self.subTest(name=name):
                self.make_assets({"ads-launcher.exe": b"launcher", name: b"x"})
                result = self.run_script(target=self.work / f"r{abs(hash(name))}")
                self.assertNotEqual(result.returncode, 0, name)
                self.assertIn("reserved name", result.stdout + result.stderr)

    def test_accepts_a_zip64_directory_within_the_configured_limit(self) -> None:
        path = self.zip_with_entries(70000)
        ok = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 100000", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
        over = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 60000", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(over.returncode, 0)
        self.assertIn("too many entries", over.stdout + over.stderr)

    def test_counts_the_records_not_the_declared_total(self) -> None:
        path = self.zip_with_entries(10, declared=1)
        result = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 5", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("too many entries", result.stdout + result.stderr)

    def test_a_zip64_marker_in_a_disk_field_is_read_from_the_zip64_record(self) -> None:
        path = self.zip_with_entries(70000)
        raw = path.read_bytes()
        end = raw.rfind(b"PK\x05\x06")
        # Small 32-bit totals, but a disk field the reader treats as the ZIP64 marker.
        raw = raw[:end + 4] + struct.pack("<HHHHII", 0xFFFF, 0xFFFF, 1, 1, 0, 0) + raw[end + 20:]
        path.write_bytes(raw)
        result = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 5", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("too many entries", result.stdout + result.stderr)

    def test_a_decoy_zip64_record_does_not_hide_the_real_directory(self) -> None:
        path = self.zip_with_entries(20)
        raw = path.read_bytes()
        end = raw.rfind(b"PK\x05\x06")
        real_start = struct.unpack_from("<I", raw, end + 16)[0]
        # A ZIP64 record that points at a tiny fake directory, while the 32-bit fields keep the real one.
        record = struct.pack("<IQHHIIQQQQ", 0x06064B50, 44, 45, 45, 0, 0, 1, 1, 10, 0)
        locator = struct.pack("<IIQI", 0x07064B50, 0, end, 1)
        eocd = raw[end:end + 4] + struct.pack("<HHHHII", 0, 0, 1, 1, 0xFFFFFFFF, real_start) + raw[end + 20:]
        path.write_bytes(raw[:end] + record + locator + eocd)
        result = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 5", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("too many entries", result.stdout + result.stderr)

    def test_an_oversized_zip64_locator_offset_is_a_clean_refusal(self) -> None:
        path = self.zip_with_entries(70000)
        raw = path.read_bytes()
        end = raw.rfind(b"PK\x05\x06")
        locator = end - 20
        self.assertEqual(raw[locator:locator + 4], b"PK\x06\x07")
        raw = raw[:locator + 8] + b"\xff" * 8 + raw[locator + 16:]
        path.write_bytes(raw)
        result = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 100000", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("archive directory not found", result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
