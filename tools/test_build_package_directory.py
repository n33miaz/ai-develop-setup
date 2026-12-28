import json
import unittest
import zipfile
from pathlib import Path
from unittest import mock

from build_package_testkit import FILES, PackageTestCase, build_package


class PackageTest(PackageTestCase):
    def extracted(self):
        archive, manifest_path = self.make()
        target = self.root / "extracted"
        with zipfile.ZipFile(archive) as zf:
            zf.extractall(target)
        return manifest_path, target

    def test_directory_matches_manifest(self):
        manifest_path, target = self.extracted()
        result = build_package.verify_directory(manifest_path, target)
        self.assertEqual(len(result["files"]), len(FILES))

    def test_directory_tampered_file_fails(self):
        manifest_path, target = self.extracted()
        (target / "docs" / "readme.txt").write_bytes(b"HELLO\n")
        with self.assertRaisesRegex(build_package.PackageError, "diverge"):
            build_package.verify_directory(manifest_path, target)

    def test_directory_truncated_file_fails(self):
        manifest_path, target = self.extracted()
        (target / "bin" / "ads.exe").write_bytes(FILES["bin/ads.exe"][:-3])
        with self.assertRaisesRegex(build_package.PackageError, "diverge"):
            build_package.verify_directory(manifest_path, target)

    def test_directory_extra_file_fails(self):
        manifest_path, target = self.extracted()
        (target / "extra.dll").write_bytes(b"x")
        with self.assertRaisesRegex(build_package.PackageError, r"a mais: \['extra.dll'\]"):
            build_package.verify_directory(manifest_path, target)

    def test_directory_missing_file_fails(self):
        manifest_path, target = self.extracted()
        (target / "docs" / "readme.txt").unlink()
        with self.assertRaisesRegex(build_package.PackageError, "a menos"):
            build_package.verify_directory(manifest_path, target)

    def test_directory_enumeration_error_fails_closed(self):
        manifest_path, target = self.extracted()
        hidden = target / "hidden"
        hidden.mkdir()
        (hidden / "extra.bin").write_bytes(b"x")
        real_scandir = build_package.os.scandir

        def scandir_denying_hidden(path="."):
            if Path(path) == hidden.resolve():
                raise PermissionError(13, "access denied", str(path))
            return real_scandir(path)

        with mock.patch.object(build_package.os, "scandir", side_effect=scandir_denying_hidden) as scandir:
            with self.assertRaisesRegex(build_package.PackageError, "enumerar a pasta do pacote"):
                build_package.verify_directory(manifest_path, target)
            argv = ["verify-dir", "--manifest", str(manifest_path), "--dir", str(target)]
            self.assertEqual(build_package.main(argv), 1)
        self.assertTrue(any(Path(call.args[0]) == hidden.resolve() for call in scandir.call_args_list))

    def test_directory_unreadable_file_fails_closed(self):
        manifest_path, target = self.extracted()
        with mock.patch.object(build_package, "sha256_file", side_effect=PermissionError(13, "access denied")):
            with self.assertRaisesRegex(build_package.PackageError, "não foi possível ler o arquivo do pacote"):
                build_package.verify_directory(manifest_path, target)
            argv = ["verify-dir", "--manifest", str(manifest_path), "--dir", str(target)]
            self.assertEqual(build_package.main(argv), 1)

    def test_directory_manifest_path_traversal_fails(self):
        manifest_path, target = self.extracted()
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        manifest["files"][0]["path"] = "../outside.bin"
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaisesRegex(build_package.PackageError, "caminho inválido"):
            build_package.verify_directory(manifest_path, target)

    def test_directory_symlink_fails(self):
        manifest_path, target = self.extracted()
        outside = self.root / "outside.txt"
        outside.write_bytes(b"hello\n")
        link = target / "docs" / "readme.txt"
        link.unlink()
        try:
            link.symlink_to(outside)
        except (OSError, NotImplementedError):
            self.skipTest("symlinks unavailable")
        with self.assertRaisesRegex(build_package.PackageError, "link simbólico"):
            build_package.verify_directory(manifest_path, target)

    def test_directory_cli_exit_codes(self):
        manifest_path, target = self.extracted()
        argv = ["verify-dir", "--manifest", str(manifest_path), "--dir", str(target)]
        self.assertEqual(build_package.main(argv), 0)
        (target / "empty.dat").write_bytes(b"x")
        self.assertEqual(build_package.main(argv), 1)


if __name__ == "__main__":
    unittest.main()
