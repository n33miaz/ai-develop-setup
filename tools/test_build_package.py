import base64
import datetime
import hashlib
import json
import os
import re
import shutil
import sys
import tempfile
import tomllib
import unittest
import zipfile
from unittest import mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "package"))
import build_package  # noqa: E402

FILES = {"bin/ads.exe": b"binary\x00bytes", "docs/readme.txt": b"hello\n", "empty.dat": b""}


def sha(data):
    return hashlib.sha256(data).hexdigest()


CONTRACTS = Path(__file__).resolve().parent.parent / "contracts"
COMMIT = "89abcdef0123456789abcdef0123456789abcdef"
CREATED_AT = "2030-01-03T10:00:00Z"
# Same cases as the date-time test in crates/contracts/src/support.rs.
REAL_TIMES = ("2026-01-31T00:00:00Z", "2024-02-29T23:59:59.123456Z", "2026-12-31T23:59:60Z", "0000-02-29T00:00:00Z")
UNREAL_TIMES = (
    "2026-02-29T00:00:00Z", "2026-13-01T00:00:00Z", "2026-04-31T00:00:00Z", "2026-01-00T00:00:00Z",
    "2026-01-01T24:00:00Z", "2026-01-01T00:60:00Z", "2026-01-01T00:00:60Z", "2026-12-31T23:59:61Z",
    "2026-01-01", "",
)
# Paths the relpath contract allows but crates/launcher/src/verify.rs refuses.
LAUNCHER_REFUSED = (
    "bin//daemon", "bin/./daemon", "./daemon", "bin/", "bin/daemon.", "bin./daemon", "bin/con", "bin/nul.txt",
    "bin/aux.exe", "PRN", "con/readme.txt", "COM0", "com1.log", "bin/LpT9.x",
)


def load_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def schema_errors(value, schema):
    """Só as palavras-chave que este contrato usa; o CI não instala validador de JSON Schema."""
    known = {"$schema", "$id", "$ref", "title", "description", "examples", "type", "const", "pattern", "format",
             "not", "minLength", "maxLength", "minItems", "items", "properties", "required", "additionalProperties"}
    assert set(schema) <= known, set(schema) - known
    if "$ref" in schema:
        name = schema["$ref"][len("urn:ads:"):].rsplit(":", 1)
        file = "%s.v%s.schema.json" % (name[0].replace(":", "."), name[1])
        return schema_errors(value, load_json(CONTRACTS / "schemas" / file))
    kinds = {"object": dict, "array": list, "string": str}
    if "type" in schema and not isinstance(value, kinds[schema["type"]]):
        return ["type"]
    errors = []
    if "const" in schema and value != schema["const"]:
        errors.append("const")
    if isinstance(value, str):
        if "pattern" in schema and not re.search(schema["pattern"], value):
            errors.append("pattern")
        if len(value) < schema.get("minLength", 0) or len(value) > schema.get("maxLength", len(value)):
            errors.append("length")
        if "not" in schema and re.search(schema["not"]["pattern"], value):
            errors.append("not")
        if schema.get("format") == "date-time":
            text = value[:19]
            if text.endswith("T23:59:60"):
                text = text[:-2] + "59"
            # `datetime` não tem o ano 0000; 2000 tem o mesmo calendário.
            if text.startswith("0000"):
                text = "2000" + text[4:]
            try:
                datetime.datetime.strptime(text, "%Y-%m-%dT%H:%M:%S")
            except ValueError:
                errors.append("format")
    if isinstance(value, list):
        if len(value) < schema.get("minItems", 0):
            errors.append("minItems")
        for item in value:
            errors += schema_errors(item, schema.get("items", {}))
    if isinstance(value, dict):
        properties = schema.get("properties", {})
        errors += ["required"] * len(set(schema.get("required", [])) - set(value))
        if schema.get("additionalProperties") is False:
            errors += ["additionalProperties"] * len(set(value) - set(properties))
        for key in set(value) & set(properties):
            errors += schema_errors(value[key], properties[key])
    return errors


def goldens(contract, kind):
    paths = sorted((CONTRACTS / "golden" / contract / kind).glob("[0-9]*.json"))
    assert paths, (contract, kind)
    return [(path.name, load_json(path)) for path in paths]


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
        self.assertEqual(found, ["ads-launcher.exe", "ads-daemon.exe", "ads-ptyhost.exe", "ads-shell.exe", "ads-status-line.exe"])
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

    def make_update(self, name="out", commit=COMMIT, created_at=CREATED_AT):
        build_package.build(self.source, "0.1.0", self.root / name, commit, created_at)
        return self.root / name / "ads-0.1.0.update.json"

    def test_update_manifest_name_is_the_launcher_default(self):
        source = Path(__file__).resolve().parent.parent / "crates" / "launcher" / "src" / "verify.rs"
        suffix = re.search(r'const MANIFEST_SUFFIX: &str = "([^"]+)";', source.read_text(encoding="utf-8"))[1]
        update = self.make_update()
        # The launcher looks beside the extracted folder, which takes the archive name.
        self.assertEqual(update.name, "ads-0.1.0" + suffix)

    def test_update_manifest_follows_the_contract(self):
        manifest = load_json(self.make_update())
        schema = load_json(CONTRACTS / "schemas" / "record.update-manifest.v1.schema.json")
        self.assertEqual(schema_errors(manifest, schema), [])
        self.assertEqual(
            manifest,
            {
                "version": 1,
                "build": "dev-20300103-89abcdef0123",
                "commit": COMMIT,
                "created_at": CREATED_AT,
                "files": [{"path": n, "sha256": "sha256:" + sha(d)} for n, d in sorted(FILES.items())],
            },
        )
        reference = dict(goldens("record.update-manifest.v1", "valid"))["02-variant1.json"]
        self.assertEqual(set(manifest), set(reference))
        self.assertEqual(set(manifest["files"][0]), set(reference["files"][0]))
        self.assertEqual(manifest["build"], reference["build"])

    def test_schema_check_agrees_with_goldens(self):
        schema = load_json(CONTRACTS / "schemas" / "record.update-manifest.v1.schema.json")
        for name, value in goldens("record.update-manifest.v1", "valid"):
            self.assertEqual(schema_errors(value, schema), [], name)
        for name, value in goldens("record.update-manifest.v1", "invalid"):
            self.assertNotEqual(schema_errors(value, schema), [], name)

    def test_update_inputs_agree_with_goldens(self):
        for name, value in goldens("common.timestamp.v1", "valid"):
            build_package.update_header(COMMIT, value)
        for name, value in goldens("common.timestamp.v1", "invalid"):
            if isinstance(value, str):
                with self.assertRaises(build_package.PackageError, msg=name):
                    build_package.update_header(COMMIT, value)
        for name, value in goldens("common.relpath.v1", "valid"):
            build_package.check_update_path(value)
        for name, value in goldens("common.relpath.v1", "invalid"):
            with self.assertRaises(build_package.PackageError, msg=name):
                build_package.check_update_path(value)

    def test_update_path_limits(self):
        for good in ("a" * 255, "a/" + "b" * 255, "c" * 129 + "/" + "d" * 130, "a..b/..c", ".hidden"):
            build_package.check_update_path(good)
        for bad in ("a" * 256, "a/" + "b" * 256, "c" * 130 + "/" + "d" * 130, "a/..", "a b", "a+b", "caf\u00e9", "a\n"):
            with self.assertRaises(build_package.PackageError, msg=repr(bad)):
                build_package.check_update_path(bad)

    def test_update_manifest_is_deterministic(self):
        first, second = self.make_update("a"), self.make_update("b")
        self.assertEqual(first.read_bytes(), second.read_bytes())
        self.assertNotIn(b"\r", first.read_bytes())

    def test_update_arguments_leave_the_package_unchanged(self):
        archive, manifest_path = build_package.build(self.source, "0.1.0", self.root / "plain")
        self.assertEqual(sorted(p.name for p in archive.parent.iterdir()), ["ads-0.1.0.manifest.json", "ads-0.1.0.zip"])
        update = self.make_update()
        self.assertEqual((update.parent / archive.name).read_bytes(), archive.read_bytes())
        self.assertEqual((update.parent / manifest_path.name).read_bytes(), manifest_path.read_bytes())

    def test_partial_or_invalid_update_arguments_write_nothing(self):
        cases = [(COMMIT, None), (None, CREATED_AT), ("", ""), (COMMIT, ""), ("", CREATED_AT)]
        cases += [(bad, CREATED_AT) for bad in (COMMIT[:12], COMMIT.upper(), "g" * 40, COMMIT + "\n")]
        bad_times = ("2030-01-03", "2030-01-03T10:00:00+00:00", "2030-02-30T10:00:00Z", CREATED_AT + "\n")
        cases += [(COMMIT, bad) for bad in bad_times]
        for commit, created_at in cases:
            with self.assertRaises(build_package.PackageError, msg=repr((commit, created_at))):
                build_package.build(self.source, "0.1.0", self.root / "refused", commit, created_at)
            self.assertFalse((self.root / "refused").exists())

    def test_refused_path_writes_nothing_only_with_update_arguments(self):
        (self.source / "docs" / "read me.txt").write_bytes(b"x")
        with self.assertRaisesRegex(build_package.PackageError, "read me.txt"):
            self.make_update("refused")
        self.assertFalse((self.root / "refused").exists())
        self.make("plain")

    def test_update_timestamp_matches_the_contract(self):
        for good in REAL_TIMES:
            header = build_package.update_header(COMMIT, good)
            self.assertEqual(header["created_at"], good)
            self.assertEqual(header["build"], "dev-%s-%s" % (good[:10].replace("-", ""), COMMIT[:12]))
        for bad in UNREAL_TIMES:
            with self.assertRaises(build_package.PackageError, msg=repr(bad)):
                build_package.update_header(COMMIT, bad)

    def test_schema_check_timestamp_matches_the_contract(self):
        schema = load_json(CONTRACTS / "schemas" / "common.timestamp.v1.schema.json")
        for good in REAL_TIMES:
            self.assertEqual(schema_errors(good, schema), [], good)
        for bad in UNREAL_TIMES:
            self.assertNotEqual(schema_errors(bad, schema), [], repr(bad))

    def test_update_path_follows_the_launcher_rules(self):
        for bad in LAUNCHER_REFUSED:
            with self.assertRaises(build_package.PackageError, msg=bad):
                build_package.check_update_path(bad)
        for good in ("bin/ads-daemon.exe", "com10", "lpt", "console", "conn", "prn1", "a.con", ".con", "xcon/a"):
            build_package.check_update_path(good)

    def test_launcher_refused_names_write_nothing_only_with_update_arguments(self):
        # Windows cannot create most of these names, so the file listing is replaced.
        real = self.source / "empty.dat"
        cases = [[name] for name in ("bin/daemon.", "bin/aux.exe", "con/readme.txt")]
        cases.append(["bin/DAEMON", "bin/daemon"])
        for index, names in enumerate(cases):
            listed = [(name, real) for name in names]
            with mock.patch.object(build_package, "collect", return_value=listed):
                with self.assertRaisesRegex(build_package.PackageError, names[-1], msg=repr(names)):
                    self.make_update("refused")
                self.assertFalse((self.root / "refused").exists())
                self.make("plain-%d" % index)

    def test_path_that_is_both_file_and_folder_writes_nothing_only_with_update_arguments(self):
        real = self.source / "empty.dat"
        cases = (["BIN", "bin/daemon"], ["bin/daemon", "BIN"], ["A/b/C/d", "a/B"])
        for index, names in enumerate(cases):
            with self.subTest(names=names):
                with mock.patch.object(build_package, "collect", return_value=[(name, real) for name in names]):
                    with self.assertRaisesRegex(build_package.PackageError, max(names, key=len)):
                        self.make_update("refused-%d" % index)
                    self.assertFalse((self.root / ("refused-%d" % index)).exists())
                    self.make("plain-%d" % index)

    def test_paths_that_only_share_leading_text_are_accepted(self):
        names = ("bin", "bin-x/daemon", "bin.d/daemon", "binary", "lib/bin/daemon", "lib/bin.txt")
        listed = [(name, self.source / "empty.dat") for name in names]
        with mock.patch.object(build_package, "collect", return_value=listed):
            manifest = load_json(self.make_update())
        self.assertEqual([item["path"] for item in manifest["files"]], list(names))

    def test_update_cli(self):
        out = self.root / "cli"
        argv = ["build", "--source", str(self.source), "--version", "0.1.0", "--out", str(out)]
        self.assertEqual(build_package.main(argv + ["--commit", COMMIT]), 1)
        self.assertEqual(build_package.main(argv + ["--created-at", CREATED_AT]), 1)
        self.assertFalse(out.exists())
        self.assertEqual(build_package.main(argv + ["--commit", COMMIT, "--created-at", CREATED_AT]), 0)
        self.assertTrue((out / "ads-0.1.0.update.json").is_file())


SIGN_SEED = bytes([7]) * 32
OTHER_SEED = bytes([9]) * 32
# RFC 8032, section 7.1, test 1 (empty message) and test 2 (one byte).
RFC_VECTORS = (
    ("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60", "",
     "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
     "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"),
    ("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb", "72",
     "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
     "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"),
)
INSTALLER_TOML = Path(__file__).resolve().parent.parent / "defaults" / "installer.toml"
GOLDEN = Path(__file__).resolve().parent.parent / "crates" / "launcher" / "tests" / "fixtures" / "signed-manifest"


class SigningTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)
        self.manifest = self.dir / "ads-1.0.0.update.json"
        self.manifest.write_bytes(b'{"version": 1}\n')
        self.private = self.write_key("private.key", SIGN_SEED)
        self.public = self.write_key("public.key", build_package.ed25519_public_key(SIGN_SEED))

    def write_key(self, name, raw):
        path = self.dir / name
        path.write_text(base64.b64encode(raw).decode() + "\n", encoding="ascii")
        path.chmod(0o600)
        return path

    def run_cli(self, *args):
        with mock.patch("sys.stderr") as err, mock.patch("sys.stdout") as out:
            code = build_package.main([str(a) for a in args])
        text = "".join(call.args[0] for call in err.write.call_args_list + out.write.call_args_list)
        return code, text

    def test_rfc_8032_vectors(self):
        for seed, message, public, signature in RFC_VECTORS:
            seed, message = bytes.fromhex(seed), bytes.fromhex(message)
            self.assertEqual(build_package.ed25519_public_key(seed).hex(), public)
            self.assertEqual(build_package.ed25519_sign(seed, message).hex(), signature)
            self.assertTrue(build_package.ed25519_verify(bytes.fromhex(public), message, bytes.fromhex(signature)))

    def test_default_suffix_matches_launcher_config(self):
        config = tomllib.loads(INSTALLER_TOML.read_text(encoding="utf-8"))
        self.assertEqual(build_package.SIGNATURE_SUFFIX, config["manifest_signature_suffix"])

    def test_sign_writes_one_base64_line_next_to_the_manifest(self):
        code, _ = self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private)
        self.assertEqual(code, 0)
        raw = (self.dir / "ads-1.0.0.update.json.sig").read_bytes()
        self.assertTrue(raw.endswith(b"\n") and raw.count(b"\n") == 1)
        self.assertEqual(len(base64.b64decode(raw.strip(), validate=True)), 64)
        code, _ = self.run_cli("verify-sig", "--manifest", self.manifest, "--public-key", self.public)
        self.assertEqual(code, 0)

    def test_tampered_manifest_is_refused(self):
        self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private)
        self.manifest.write_bytes(b'{"version": 2}\n')
        code, text = self.run_cli("verify-sig", "--manifest", self.manifest, "--public-key", self.public)
        self.assertEqual(code, 1)
        self.assertIn("não confere", text)

    def test_tampered_signature_is_refused(self):
        self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private)
        sig = self.dir / "ads-1.0.0.update.json.sig"
        raw = bytearray(base64.b64decode(sig.read_text()))
        raw[0] ^= 1
        sig.write_text(base64.b64encode(bytes(raw)).decode() + "\n")
        self.assertEqual(self.run_cli("verify-sig", "--manifest", self.manifest, "--public-key", self.public)[0], 1)

    def test_signature_with_scalar_out_of_range_is_refused(self):
        seed = SIGN_SEED
        signature = build_package.ed25519_sign(seed, b"x")
        malleable = signature[:32] + (int.from_bytes(signature[32:], "little") + build_package._L).to_bytes(32, "little")
        public = build_package.ed25519_public_key(seed)
        self.assertTrue(build_package.ed25519_verify(public, b"x", signature))
        self.assertFalse(build_package.ed25519_verify(public, b"x", malleable))

    def test_wrong_key_is_refused(self):
        self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private)
        other = self.write_key("other.pub", build_package.ed25519_public_key(OTHER_SEED))
        self.assertEqual(self.run_cli("verify-sig", "--manifest", self.manifest, "--public-key", other)[0], 1)

    def test_missing_signature_or_malformed_key_is_refused(self):
        self.assertEqual(self.run_cli("verify-sig", "--manifest", self.manifest, "--public-key", self.public)[0], 1)
        bad = self.dir / "bad.key"
        bad.write_text("not base64 !!\n")
        self.assertEqual(self.run_cli("sign", "--manifest", self.manifest, "--private-key", bad)[0], 1)
        short = self.write_key("short.key", b"\x01" * 31)
        self.assertEqual(self.run_cli("sign", "--manifest", self.manifest, "--private-key", short)[0], 1)
        self.assertFalse((self.dir / "ads-1.0.0.update.json.sig").exists())

    @unittest.skipUnless(os.name == "posix", "POSIX permission bits")
    def test_private_key_readable_by_others_is_refused(self):
        self.private.chmod(0o644)
        code, text = self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private)
        self.assertEqual(code, 1)
        self.assertIn("permissões", text)
        self.assertFalse((self.dir / "ads-1.0.0.update.json.sig").exists())
        self.assertEqual(self.run_cli("public-key", "--private-key", self.private)[0], 1)
        self.private.chmod(0o600)
        self.assertEqual(self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private)[0], 0)

    def test_private_key_never_appears_in_output(self):
        secret = self.private.read_text().strip()
        bad = self.dir / "bad.key"
        bad.write_text(secret + "AAAA\n")
        outputs = [
            self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private)[1],
            self.run_cli("sign", "--manifest", self.manifest, "--private-key", bad)[1],
            self.run_cli("public-key", "--private-key", self.private)[1],
            self.run_cli("sign", "--manifest", self.dir / "missing.json", "--private-key", self.private)[1],
        ]
        for text in outputs:
            self.assertNotIn(secret, text)
            self.assertNotIn(SIGN_SEED.hex(), text)

    def test_custom_suffix(self):
        self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private, "--suffix", ".sig2")
        self.assertTrue((self.dir / "ads-1.0.0.update.json.sig2").is_file())
        self.assertEqual(self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private, "--suffix", "sig")[0], 1)

    def test_suffix_matches_launcher_validation(self):
        for bad in (".sig:alt", ".sig ", ".", ".sig.", ".sig*", ".sig\\x",".sig/x"):
            self.assertEqual(self.run_cli("sign", "--manifest", self.manifest, "--private-key", self.private, "--suffix", bad)[0], 1, bad)
        self.assertEqual(sorted(p.name for p in self.dir.iterdir() if ".update.json." in p.name), [])

    def test_build_with_bad_key_writes_nothing(self):
        source = self.dir / "src"
        source.mkdir()
        (source / "a.txt").write_bytes(b"a")
        for key in (self.dir / "missing.key", self.dir / "bad.key"):
            (self.dir / "bad.key").write_text("not base64 !!\n")
            if os.name == "posix":
                os.chmod(self.dir / "bad.key", 0o600)
            out = self.dir / "out"
            with self.assertRaises(build_package.PackageError):
                build_package.build(source, "1.0.0", out, COMMIT, CREATED_AT, key)
            self.assertFalse(out.exists(), key.name)

    def test_build_signs_only_when_a_key_is_given(self):
        source = self.dir / "src"
        source.mkdir()
        (source / "a.txt").write_bytes(b"a")
        plain = self.dir / "plain"
        build_package.build(source, "1.0.0", plain, COMMIT, CREATED_AT)
        self.assertEqual(sorted(p.suffix for p in plain.iterdir()), [".json", ".json", ".zip"])
        signed = self.dir / "signed"
        build_package.build(source, "1.0.0", signed, COMMIT, CREATED_AT, self.private)
        sig = signed / "ads-1.0.0.update.json.sig"
        self.assertTrue(sig.is_file())
        build_package.verify_signature(signed / "ads-1.0.0.update.json", self.public)
        with self.assertRaises(build_package.PackageError):
            build_package.build(source, "1.0.0", self.dir / "nocommit", private_key=self.private)

    def test_golden_signature_matches_the_launcher_fixture(self):
        manifest = GOLDEN / "pkg.update.json"
        self.assertEqual(
            (GOLDEN / "pkg.update.json.sig").read_text(), base64.b64encode(
                build_package.ed25519_sign(SIGN_SEED, manifest.read_bytes())).decode() + "\n")
        build_package.verify_signature(manifest, GOLDEN / "test.pub")


if __name__ == "__main__":
    unittest.main()
