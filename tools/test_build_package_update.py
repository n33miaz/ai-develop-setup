import datetime
import json
import re
import unittest
from pathlib import Path
from unittest import mock

from build_package_testkit import (
    COMMIT,
    CREATED_AT,
    FILES,
    LAUNCHER_REFUSED,
    PackageTestCase,
    build_package,
    sha,
)


CONTRACTS = Path(__file__).resolve().parent.parent / "contracts"
# Same cases as the date-time test in crates/contracts/src/support.rs.
REAL_TIMES = ("2026-01-31T00:00:00Z", "2024-02-29T23:59:59.123456Z", "2026-12-31T23:59:60Z", "0000-02-29T00:00:00Z")
UNREAL_TIMES = (
    "2026-02-29T00:00:00Z", "2026-13-01T00:00:00Z", "2026-04-31T00:00:00Z", "2026-01-00T00:00:00Z",
    "2026-01-01T24:00:00Z", "2026-01-01T00:60:00Z", "2026-01-01T00:00:60Z", "2026-12-31T23:59:61Z",
    "2026-01-01", "",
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


class PackageTest(PackageTestCase):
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


if __name__ == "__main__":
    unittest.main()
