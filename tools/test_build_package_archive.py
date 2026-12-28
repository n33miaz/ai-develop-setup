import json
import unittest
import zipfile
from unittest import mock

from build_package_testkit import FILES, PackageTestCase, build_package, sha


class PackageTest(PackageTestCase):
    def test_manifest_lists_every_file_with_its_hash(self):
        archive, manifest_path = self.make()
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        self.assertEqual(manifest["schema"], "urn:ads:manifest:package:1")
        self.assertEqual(manifest["version"], "0.1.0-dev.20261129.1+abc1234")
        self.assertEqual(
            manifest["files"],
            [{"path": n, "size": len(d), "sha256": sha(d)} for n, d in sorted(FILES.items())],
        )
        self.assertEqual(manifest["archive"]["sha256"], sha(archive.read_bytes()))
        build_package.verify(manifest_path, archive)

    def test_build_is_deterministic(self):
        first, _ = self.make("a")
        second, _ = self.make("b")
        self.assertEqual(first.read_bytes(), second.read_bytes())

    def test_changed_entry_content_fails(self):
        archive, manifest_path = self.make()
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        tampered = self.root / "tampered.zip"
        with zipfile.ZipFile(archive) as src, zipfile.ZipFile(tampered, "w") as dst:
            for info in src.infolist():
                data = b"evil" if info.filename == "docs/readme.txt" else src.read(info)
                dst.writestr(info.filename, data)
        manifest["archive"]["sha256"] = sha(tampered.read_bytes())
        manifest["archive"]["size"] = tampered.stat().st_size
        forged = self.root / "forged.json"
        forged.write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaisesRegex(build_package.PackageError, "docs/readme.txt"):
            build_package.verify(forged, tampered)

    def test_changed_archive_fails(self):
        archive, manifest_path = self.make()
        archive.write_bytes(archive.read_bytes() + b"x")
        with self.assertRaises(build_package.PackageError):
            build_package.verify(manifest_path, archive)

    def test_changed_manifest_hash_fails(self):
        archive, manifest_path = self.make()
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        manifest["files"][0]["sha256"] = "0" * 64
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaisesRegex(build_package.PackageError, "diverge"):
            build_package.verify(manifest_path, archive)

    def test_missing_or_extra_entry_fails(self):
        archive, manifest_path = self.make()
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        dropped = dict(manifest, files=manifest["files"][1:])
        manifest_path.write_text(json.dumps(dropped), encoding="utf-8")
        with self.assertRaisesRegex(build_package.PackageError, "entradas divergem"):
            build_package.verify(manifest_path, archive)
        extra = dict(manifest, files=manifest["files"] + [{"path": "x.bin", "size": 0, "sha256": sha(b"")}])
        manifest_path.write_text(json.dumps(extra), encoding="utf-8")
        with self.assertRaisesRegex(build_package.PackageError, "entradas divergem"):
            build_package.verify(manifest_path, archive)

    def test_members_are_opened_with_zip64(self):
        flags = []
        real_open = zipfile.ZipFile.open

        def spy(archive, name, mode="r", pwd=None, *, force_zip64=False):
            if mode == "w":
                flags.append(force_zip64)
            return real_open(archive, name, mode, pwd, force_zip64=force_zip64)

        with mock.patch.object(zipfile.ZipFile, "open", spy):
            self.make()
        self.assertEqual(flags, [True] * len(FILES))

    def test_cli_exit_codes(self):
        out = self.root / "cli"
        argv = ["build", "--source", str(self.source), "--version", "0.1.0", "--out", str(out)]
        self.assertEqual(build_package.main(argv), 0)
        manifest, archive = out / "ads-0.1.0.manifest.json", out / "ads-0.1.0.zip"
        check = ["verify", "--manifest", str(manifest), "--archive", str(archive)]
        self.assertEqual(build_package.main(check), 0)
        archive.write_bytes(b"junk")
        self.assertEqual(build_package.main(check), 1)


if __name__ == "__main__":
    unittest.main()
