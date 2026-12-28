import base64
import os
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

from build_package_testkit import COMMIT, CREATED_AT, build_package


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
