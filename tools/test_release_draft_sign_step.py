"""Draft release: the workflow's sign step, run with a fixture key."""

import base64
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from release_draft_testkit import ARCHIVE, MANIFEST, SHA, SIGNATURE, SORT_DOUBLE, VERSION, run_script  # noqa: E402
from build_package_testkit import LAUNCHER_REFUSED  # noqa: E402
from workflow_testkit import ROOT  # noqa: E402


def repack(files, archived=None, edit=lambda raw: raw, **header):
    """Replaces the package with one whose manifests agree on `files`; the archive may hold or keep something else."""
    def change(folder):
        package = folder / "package"
        archive = package / f"ads-{VERSION}.zip"
        with zipfile.ZipFile(archive, "w") as target:
            for path, data in archived or files:
                target.writestr(path, data)
        raw = edit(archive.read_bytes())
        archive.write_bytes(raw)
        listed = [{"path": path, "sha256": hashlib.sha256(data).hexdigest()} for path, data in files]
        (package / f"ads-{VERSION}.manifest.json").write_text(json.dumps(
            {"version": VERSION, "archive": {"sha256": hashlib.sha256(raw).hexdigest()}, "files": listed}
        ), encoding="utf-8")
        update = json.loads((package / MANIFEST).read_text(encoding="utf-8"))
        update.update(header, files=[dict(item, sha256="sha256:" + item["sha256"]) for item in listed])
        (package / MANIFEST).write_text(json.dumps(update), encoding="utf-8")
    return change


def rewrite(old, new):
    """Replaces the first `old` in the raw update manifest, keeping spellings that json.dumps would normalize."""
    def change(folder):
        path = folder / "package" / MANIFEST
        text = path.read_text(encoding="utf-8")
        if old not in text:
            raise AssertionError(f"{old!r} is not in the update manifest")
        path.write_text(text.replace(old, new, 1), encoding="utf-8", newline="\n")
    return change


def openssl_with_ed25519():
    if not shutil.which("openssl"):
        return False
    with tempfile.TemporaryDirectory() as folder:
        result = subprocess.run(
            ["openssl", "genpkey", "-algorithm", "ed25519", "-out", "k.pem"], cwd=folder, capture_output=True
        )
        return result.returncode == 0


@unittest.skipUnless(openssl_with_ed25519() and shutil.which("unzip"), "needs openssl with Ed25519 and unzip")
class SignStepTest(unittest.TestCase):
    """Runs the sign step over a package built from the fixture, with a throwaway key."""

    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory()
        root = Path(cls.scratch.name)
        subprocess.run(
            [sys.executable, str(ROOT / "tools/package/build_package.py"), "build",
             "--source", str(ROOT / "tools/package/fixture"), "--version", VERSION, "--out", str(root / "built"),
             "--commit", SHA, "--created-at", "2026-12-06T00:00:00Z"],
            check=True, capture_output=True,
        )
        for name, args in (
            ("ed25519.pem", ["-algorithm", "ed25519"]),
            ("p256.pem", ["-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256"]),
        ):
            subprocess.run(["openssl", "genpkey", *args, "-out", name], cwd=root, check=True, capture_output=True)

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def key(self, name):
        return (Path(self.scratch.name) / name).read_text(encoding="utf-8")

    def public_hex(self, name):
        der = subprocess.run(["openssl", "pkey", "-in", name, "-pubout", "-outform", "DER"], cwd=self.scratch.name,
                             check=True, capture_output=True).stdout
        return der[-32:].hex()

    def sign(self, key, drop=None, tamper=None, trusted=None, doubles=""):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        shutil.copytree(Path(self.scratch.name) / "built", folder / "package")
        if drop:
            (folder / "package" / drop).unlink()
        if tamper:
            tamper(folder)
        (folder / "tmp").mkdir()
        env = dict(
            MODE="create", VERSION=VERSION, SHA=SHA, ARCHIVE=ARCHIVE, MANIFEST=MANIFEST, SIGNATURE=SIGNATURE,
            SIGNING_KEY=key, RUNNER_TEMP="tmp", GITHUB_STEP_SUMMARY="summary",
            TRUSTED_KEYS=self.public_hex("ed25519.pem") if trusted is None else trusted,
        )
        return run_script("sign", folder, env, doubles), folder

    def test_signature_verifies_against_the_exact_manifest_bytes(self):
        key = self.key("ed25519.pem")
        result, folder = self.sign(key)
        self.assertEqual(result.returncode, 0, result.stderr)
        assets = folder / "assets"
        self.assertEqual(sorted(path.name for path in assets.iterdir()), sorted([ARCHIVE, MANIFEST, SIGNATURE]))
        self.assertEqual((assets / MANIFEST).read_bytes(), (folder / "package" / MANIFEST).read_bytes())
        self.assertEqual((assets / ARCHIVE).read_bytes(), (folder / "package" / ARCHIVE).read_bytes())
        text = (assets / SIGNATURE).read_text(encoding="ascii")
        self.assertRegex(text, r"^[A-Za-z0-9+/]+={0,2}\n$")
        signature = base64.b64decode(text.rstrip("\n"), validate=True)
        self.assertEqual(len(signature), 64)

        summary = (folder / "summary").read_text(encoding="utf-8")
        public = base64.b64decode(re.search(r"Public key \(base64\): `([^`]+)`", summary)[1])
        self.assertEqual(len(public), 32)
        self.assertIn(f"Public key SHA-256: `{hashlib.sha256(public).hexdigest()}`", summary)
        try:
            from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
        except ImportError:
            pass
        else:
            Ed25519PublicKey.from_public_bytes(public).verify(signature, (assets / MANIFEST).read_bytes())

        body = "".join(key.strip().splitlines()[1:-1])
        self.assertNotIn(body, result.stdout + result.stderr + summary)
        self.assertEqual(list((folder / "tmp").glob("*/key.pem")), [])

    def test_missing_or_wrong_key_signs_nothing(self):
        for name, key in (("empty", ""), ("text", "not a key"), ("p256", self.key("p256.pem"))):
            with self.subTest(key=name):
                result, folder = self.sign(key)
                self.assertEqual(result.returncode, 1)
                self.assertIn("nothing was signed", result.stdout)
                self.assertFalse((folder / "assets" / SIGNATURE).exists())
                self.assertEqual(list((folder / "tmp").glob("*/key.pem")), [])

    def test_key_outside_the_trusted_list_signs_nothing(self):
        trusted, other = self.public_hex("ed25519.pem"), "ab" * 32
        for name, keys in (("other key", other), ("no key", ""), ("part of the key", trusted[:62]),
                           ("key inside a longer word", trusted + "00"), ("pattern", "*")):
            with self.subTest(case=name):
                result, folder = self.sign(self.key("ed25519.pem"), trusted=keys)
                self.assertEqual(result.returncode, 1)
                self.assertIn("nothing was signed", result.stdout)
                self.assertFalse((folder / "assets" / SIGNATURE).exists())
                self.assertFalse((folder / "summary").exists())
                self.assertEqual(list((folder / "tmp").glob("*/key.pem")), [])
        result, _ = self.sign(self.key("ed25519.pem"), trusted=f"{other} {trusted}")
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_inconsistent_package_signs_nothing(self):
        def replace_manifest(folder):
            (folder / "package" / f"ads-{VERSION}.update.json").write_text("{}")

        def other_commit(folder):
            path = folder / "package" / f"ads-{VERSION}.update.json"
            path.write_text(path.read_text().replace(SHA, "f" * 40))

        def other_archive(folder):
            (folder / "package" / f"ads-{VERSION}.zip").write_bytes(b"not the built archive")

        def edited(edit):
            def change(folder):
                path = folder / "package" / f"ads-{VERSION}.update.json"
                data = json.loads(path.read_text(encoding="utf-8"))
                edit(data)
                path.write_text(json.dumps(data), encoding="utf-8")
            return change

        for name, change in (("empty manifest", replace_manifest), ("other commit", other_commit),
                             ("other archive", other_archive),
                             ("extra key", edited(lambda data: data.update(extra=1))),
                             ("missing field", edited(lambda data: data.pop("created_at"))),
                             ("extra file key", edited(lambda data: data["files"][0].update(mode=1)))):
            with self.subTest(case=name):
                result, folder = self.sign(self.key("ed25519.pem"), tamper=change)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertFalse((folder / "assets").exists())

    def assert_refused(self, tamper, message):
        result, folder = self.sign(self.key("ed25519.pem"), tamper=tamper)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn(message, result.stdout)
        self.assertNotIn("jq: error", result.stderr)
        self.assertFalse((folder / "assets").exists())

    def test_unreadable_archive_entry_signs_nothing(self):
        # The bytes match the manifest, but the wrong CRC makes unzip fail after writing them.
        data = b"daemon"
        crc = zlib.crc32(data).to_bytes(4, "little")
        self.assert_refused(repack([("ads-daemon.exe", data)], edit=lambda raw: raw.replace(crc, bytes(4))),
                            "the archive entry ads-daemon.exe cannot be read")

    def test_archive_entries_outside_the_manifest_sign_nothing(self):
        files = [("ads-daemon.exe", b"daemon")]
        for name, archived in (("extra", files + [("extra.txt", b"extra")]), ("other content", [("ads-daemon.exe", b"x")]),
                               ("wildcard", [("ads-*.exe", b"daemon")]), ("missing", [("other.exe", b"daemon")])):
            with self.subTest(case=name):
                self.assert_refused(repack(files, archived), "the archive entries do not match the update manifest")

    def test_entry_names_the_launcher_accepts_are_read_literally(self):
        names = ("-x", "-dash.txt", "ads-daemon.exe", "a..b/..c", ".con", "com10", "bin/console.txt", "a" * 255,
                 "dir/" + "b" * 255, "c/" + "d" * 128 + "/" + "e" * 129)
        result, folder = self.sign(self.key("ed25519.pem"), tamper=repack([(name, name.encode()) for name in names]))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((folder / "assets" / SIGNATURE).exists())

    def test_manifest_values_with_a_trailing_newline_sign_nothing(self):
        files = [("ads-daemon.exe", b"daemon")]
        for name, change in (("build", repack(files, build=f"dev-20261206-{SHA[:12]}\n")),
                             ("created_at", repack(files, created_at="2026-12-06T00:00:00Z\n")),
                             ("path", repack([("ads-daemon.exe\n", b"daemon")]))):
            with self.subTest(field=name):
                self.assert_refused(change, "does not follow the update-manifest contract")

    def test_manifests_holding_more_than_one_document_sign_nothing(self):
        def prefixed(name, document):
            def change(folder):
                path = folder / "package" / name
                path.write_bytes(document + b"\n" + path.read_bytes())
            return change

        for name, message in ((MANIFEST, "does not follow the update-manifest contract"),
                              (f"ads-{VERSION}.manifest.json", "does not describe this archive and version")):
            with self.subTest(file=name):
                self.assert_refused(prefixed(name, b'{"files":[]}'), message)

    def test_version_that_is_not_the_integer_1_signs_nothing(self):
        for value in ("1.0", "1e0", "10E-1", "01", "2", '"1"'):
            with self.subTest(version=value):
                self.assert_refused(rewrite('"version": 1', f'"version": {value}'),
                                    "does not follow the update-manifest contract")

    def test_integer_version_is_signed_whatever_the_spacing(self):
        for value in ('"version":1', '"version" \t\n:\r\n 1 \n'):
            with self.subTest(version=value):
                result, _ = self.sign(self.key("ed25519.pem"), tamper=rewrite('"version": 1', value))
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_byte_order_mark_signs_nothing(self):
        for start in ("\ufeff{", "\ufeff \n{"):
            with self.subTest(start=start):
                self.assert_refused(rewrite("{", start), "does not follow the update-manifest contract")

    def test_blanks_before_the_manifest_are_signed(self):
        result, _ = self.sign(self.key("ed25519.pem"), tamper=rewrite("{", " \t\r\n{"))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_repeated_keys_sign_nothing(self):
        # jq keeps the last value, so the valid one comes last; the launcher refuses any repetition.
        for name, old, new in (
            ("version", "{", '{"version": 1,'),
            ("other value", "{", '{"commit": "other",'),
            ("escaped name", "{", r'{"\u0062uild": "other",'),
            ("empty list", "{", '{"files": [],'),
            ("object value", "{", '{"build": {"a": 1},'),
            ("file path", '"path":', '"path": "other", "path":'),
            ("file hash", '"sha256":', '"sha256": null, "sha256":'),
        ):
            with self.subTest(case=name):
                self.assert_refused(rewrite(old, new), "does not follow the update-manifest contract")

    def test_created_at_that_is_not_a_real_time_signs_nothing(self):
        files = [("ads-daemon.exe", b"daemon")]
        for value in ("2026-02-29T00:00:00Z", "2100-02-29T00:00:00Z", "2026-04-31T00:00:00Z",
                      "2026-00-01T00:00:00Z", "2026-13-01T00:00:00Z", "2026-01-00T00:00:00Z",
                      "2026-01-01T24:00:00Z", "2026-01-01T00:60:00Z", "2026-01-01T22:59:60Z"):
            with self.subTest(created_at=value):
                self.assert_refused(repack(files, created_at=value), "does not follow the update-manifest contract")

    def test_created_at_the_launcher_accepts_is_signed(self):
        files = [("ads-daemon.exe", b"daemon")]
        for value in ("2028-02-29T00:00:00Z", "2000-02-29T00:00:00Z", "2026-12-31T23:59:60.5Z"):
            with self.subTest(created_at=value):
                result, _ = self.sign(self.key("ed25519.pem"), tamper=repack(files, created_at=value))
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_archive_directory_entries_sign_nothing(self):
        files = [("ads-daemon.exe", b"daemon")]
        for entry in ("bin/", "../escape/"):
            with self.subTest(entry=entry):
                self.assert_refused(repack(files, files + [(entry, b"")]),
                                    "the archive entries do not match the update manifest")

    def test_paths_the_launcher_refuses_sign_nothing(self):
        cases = [[path] for path in LAUNCHER_REFUSED]
        cases += [["bin/../daemon"], ["/daemon"], ["a b"], ["ads-[d]aemon.exe"], ["a" * 261], ["bin/DAEMON", "bin/daemon"]]
        for paths in cases:
            with self.subTest(paths=paths):
                self.assert_refused(repack([(path, b"daemon") for path in paths]),
                                    "does not follow the update-manifest contract")

    def test_path_that_is_both_file_and_folder_signs_nothing(self):
        for paths in (["bin", "bin/daemon"], ["a/b/c/d", "a/b"], ["BIN", "bin/daemon"]):
            with self.subTest(paths=paths):
                self.assert_refused(repack([(path, b"daemon") for path in paths]),
                                    "does not follow the update-manifest contract")

    def test_paths_that_only_share_leading_text_are_signed(self):
        names = ("bin", "bin-x/daemon", "bin.d/daemon", "binary", "lib/bin/daemon", "lib/bin.txt")
        result, _ = self.sign(self.key("ed25519.pem"), tamper=repack([(name, b"daemon") for name in names]))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_path_component_longer_than_windows_allows_signs_nothing(self):
        for path in ("a" * 256, "bin/" + "a" * 256, "a" * 256 + "/b"):
            with self.subTest(length=len(path)):
                self.assert_refused(repack([(path, b"daemon")]), "does not follow the update-manifest contract")

    def test_file_comparison_does_not_depend_on_the_locale(self):
        files = [(name, name.encode()) for name in ("ads", "ads.exe", "ads-cli.exe", "README.txt")]
        result, _ = self.sign(self.key("ed25519.pem"), tamper=repack(files), doubles=SORT_DOUBLE)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_missing_package_file_signs_nothing(self):
        result, folder = self.sign(self.key("ed25519.pem"), drop=MANIFEST)
        self.assertEqual(result.returncode, 1)
        self.assertIn("did not produce", result.stdout)
        self.assertFalse((folder / "assets").exists())


if __name__ == "__main__":
    unittest.main()
