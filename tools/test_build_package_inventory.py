import re
import shutil
import unittest
from pathlib import Path

from build_package_testkit import PackageTestCase, build_package


class PackageTest(PackageTestCase):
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
        self.assertEqual(found, ["ads-launcher.exe", "ads-daemon.exe", "ads-ptyhost.exe", "ads-shell.exe", "ads-status-line.exe", "ads-role-hook.exe"])
        self.assertEqual(build_package.main(["inventory", "--manifest", str(manifest_path)]), 0)

    def test_stage_copies_only_selected_release_binaries(self):
        source = self.inventory_source("release")
        (source / "ads-daemon.pdb").write_bytes(b"symbols")
        out = self.root / "staged"
        components = ("ads-launcher", "ads-daemon", "ads-ptyhost")
        argv = ["stage", "--source", str(source), "--out", str(out)]
        for name in components:
            argv.extend(["--component", name])
        self.assertEqual(build_package.main(argv), 0)
        expected = {name + ".exe" for name in components}
        self.assertEqual({path.name for path in out.iterdir()}, expected)
        for name in expected:
            self.assertEqual((out / name).read_bytes(), (source / name).read_bytes())
        self.assertEqual(build_package.main(argv), 1)

    def test_stage_rejects_incomplete_release_before_copying(self):
        for case, source in (
            ("missing", self.inventory_source("missing", skip="ads-daemon.exe")),
            ("empty", self.inventory_source("empty", empty="ads-daemon.exe")),
        ):
            with self.subTest(case=case):
                out = self.root / ("staged-" + case)
                with self.assertRaisesRegex(build_package.PackageError, "ads-daemon.exe"):
                    build_package.stage(source, out, ("ads-launcher", "ads-daemon", "ads-ptyhost"))
                self.assertFalse(out.exists())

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

    def test_package_has_the_role_hook_the_daemon_looks_for(self):
        source = Path(__file__).resolve().parent.parent / "crates/adapters/claude/src/role_launch.rs"
        [name] = re.findall(r'ROLE_HOOK_PROGRAM: &str = "([^"]+)"', source.read_text(encoding="utf-8"))
        self.assertIn(name, build_package.WINDOWS_COMPONENTS)

    def fixture_dir(self):
        return Path(__file__).resolve().parent / "package" / "fixture"

    def test_fixture_package_satisfies_the_default_inventory(self):
        _, manifest_path = build_package.build(self.fixture_dir(), "0.1.0", self.root / "fixture-inv")
        found = build_package.check_inventory(build_package.load_manifest(manifest_path))
        self.assertEqual(found, [name + build_package.EXE_SUFFIX for name in build_package.WINDOWS_COMPONENTS])
        self.assertEqual(build_package.main(["inventory", "--manifest", str(manifest_path)]), 0)

    def test_fixture_package_without_the_shell_fails_the_inventory(self):
        source = self.root / "fixture-no-shell"
        shutil.copytree(self.fixture_dir(), source)
        (source / "ads-shell.exe").unlink()
        _, manifest_path = build_package.build(source, "0.1.0", self.root / "fixture-inv-no-shell")
        with self.assertRaisesRegex(build_package.PackageError, "ads-shell.exe"):
            build_package.check_inventory(build_package.load_manifest(manifest_path))
        self.assertEqual(build_package.main(["inventory", "--manifest", str(manifest_path)]), 1)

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
