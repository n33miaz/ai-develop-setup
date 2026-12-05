import hashlib
import json
import sys
import tempfile
import unittest
import zipfile
from unittest import mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "package"))
import build_package  # noqa: E402

FILES = {"bin/ads.exe": b"binary\x00bytes", "docs/readme.txt": b"hello\n", "empty.dat": b""}


def sha(data):
    return hashlib.sha256(data).hexdigest()


class PackageTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.source = self.root / "source"
        for name, data in FILES.items():
            path = self.source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)

    def make(self, name="out", version="0.1.0-dev.20261129.1+abc1234"):
        return build_package.build(self.source, version, self.root / name)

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

    def test_unsafe_paths_and_version_are_rejected(self):
        for name in ("../x", "/abs", "a//b", "a\\b", "C:/x", "./a", ""):
            with self.assertRaises(build_package.PackageError, msg=name):
                build_package.check_entry_path(name)
        for version in ("1.0", "v1.0.0", "", "1.0.0-", "../1.0.0"):
            with self.assertRaises(build_package.PackageError, msg=version):
                build_package.check_version(version)

    def test_output_inside_source_or_non_empty_is_rejected(self):
        with self.assertRaises(build_package.PackageError):
            build_package.build(self.source, "0.1.0", self.source / "out")
        busy = self.root / "busy"
        busy.mkdir()
        (busy / "keep").write_text("x")
        with self.assertRaises(build_package.PackageError):
            build_package.build(self.source, "0.1.0", busy)

    def test_empty_source_is_rejected(self):
        empty = self.root / "empty"
        empty.mkdir()
        with self.assertRaises(build_package.PackageError):
            build_package.build(empty, "0.1.0", self.root / "o")

    def test_prerelease_leading_zeroes_are_rejected(self):
        for bad in ("1.0.0-01", "1.0.0-rc.01"):
            with self.assertRaises(build_package.PackageError, msg=repr(bad)):
                build_package.check_version(bad)
        for good in ("1.0.0-0", "1.0.0-rc.1", "1.0.0+001", "1.0.0-0a", "1.0.0-x.7.z.92"):
            build_package.check_version(good)

    def test_version_with_trailing_newline_is_rejected(self):
        with self.assertRaises(build_package.PackageError):
            build_package.check_version("1.0.0\n")

    def test_symlinked_source_is_rejected(self):
        link = self.root / "link"
        real_is_symlink, real_resolve = Path.is_symlink, Path.resolve
        fake_link = mock.patch.object(Path, "is_symlink", lambda p: p == link or real_is_symlink(p))
        fake_target = mock.patch.object(
            Path, "resolve", lambda p, *a, **k: real_resolve(self.source if p == link else p, *a, **k)
        )
        with fake_link, fake_target:
            with self.assertRaises(build_package.PackageError):
                build_package.build(link, "1.0.0", self.root / "out")
        build_package.build(self.source, "1.0.0", self.root / "out")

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

    def inventory_source(self, label, skip=None, empty=None):
        source = self.root / ("src-" + label)
        for name in build_package.WINDOWS_COMPONENTS:
            file = name + ".exe"
            if file == skip:
                continue
            source.mkdir(parents=True, exist_ok=True)
            (source / file).write_bytes(b"" if file == empty else b"MZ" + name.encode())
        (source / "readme.txt").write_text("x")
        return source

    def test_inventory_accepts_minimal_windows_package(self):
        _, manifest_path = build_package.build(self.inventory_source("ok"), "0.1.0", self.root / "inv")
        found = build_package.check_inventory(build_package.load_manifest(manifest_path))
        self.assertEqual(found, ["ads-launcher.exe", "ads-daemon.exe", "ads-ptyhost.exe", "ads-shell.exe"])
        self.assertEqual(build_package.main(["inventory", "--manifest", str(manifest_path)]), 0)

    def test_inventory_fails_when_any_component_is_missing(self):
        for name in build_package.WINDOWS_COMPONENTS:
            skip = name + ".exe"
            out = self.root / ("inv-" + name)
            _, manifest_path = build_package.build(self.inventory_source(name, skip=skip), "0.1.0", out)
            with self.assertRaisesRegex(build_package.PackageError, skip, msg=name):
                build_package.check_inventory(build_package.load_manifest(manifest_path))
            self.assertEqual(build_package.main(["inventory", "--manifest", str(manifest_path)]), 1)

    def test_inventory_rejects_empty_binary_and_nested_copy(self):
        source = self.inventory_source("empty", empty="ads-daemon.exe")
        _, manifest_path = build_package.build(source, "0.1.0", self.root / "inv-empty")
        with self.assertRaisesRegex(build_package.PackageError, "vazios"):
            build_package.check_inventory(build_package.load_manifest(manifest_path))
        nested = {"files": [{"path": "bin/" + n + ".exe", "size": 5} for n in build_package.WINDOWS_COMPONENTS]}
        with self.assertRaisesRegex(build_package.PackageError, "ausentes"):
            build_package.check_inventory(nested)

    def test_inventory_names_match_launcher_defaults(self):
        text = (Path(__file__).resolve().parent.parent / "defaults" / "launcher.toml").read_text(encoding="utf-8")
        for key in ("daemon_program", "ptyhost_program", "shell_program"):
            line = next(row for row in text.splitlines() if row.startswith(key))
            self.assertIn(line.split('"')[1], build_package.WINDOWS_COMPONENTS)

    def test_inventory_rejects_nested_component_names(self):
        """Nomes de componente com separador de caminho, '..' ou absolutos são rejeitados."""
        manifest = {
            "schema": "urn:ads:manifest:package:1",
            "version": "0.1.0",
            "archive": {"name": "x.zip", "size": 0, "sha256": "0" * 64},
            "files": [{"path": "ads-daemon.exe", "size": 5, "sha256": "0" * 64}],
        }
        for bad in ("bin/ads-daemon.exe", "bin\\ads-daemon.exe", "../ads-daemon.exe", "/ads-daemon.exe", "C:/ads-daemon.exe"):
            with self.assertRaisesRegex(build_package.PackageError, "inválido", msg=bad):
                build_package.check_inventory(manifest, components=(bad,))
        with self.assertRaisesRegex(build_package.PackageError, "inválido"):
            build_package.check_inventory(manifest, components=("",))


if __name__ == "__main__":
    unittest.main()
