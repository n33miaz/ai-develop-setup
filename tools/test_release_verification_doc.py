import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOC = ROOT / "docs" / "release-verification.md"
CLEAN_PC = ROOT / "docs" / "clean-pc-test.md"

PRIVATE_MARKERS = ("PRIVATE KEY", "BEGIN OPENSSH", "BEGIN PGP PRIVATE", "BEGIN RSA")


class ReleaseVerificationDocTest(unittest.TestCase):
    def setUp(self):
        self.assertTrue(DOC.is_file(), "docs/release-verification.md missing")
        self.text = DOC.read_text(encoding="utf-8")

    def test_required_sections(self):
        for needle in (
            "Chave pública de assinatura",
            "SHA-256 do lançador",
            "ads-launcher.exe",
            "Get-FileHash",
            "--public-key",
            "Aviso do Windows",
            "SmartScreen",
        ):
            self.assertIn(needle, self.text)

    def test_states_no_release_yet(self):
        self.assertIn("Ainda não há publicação assinada", self.text)
        self.assertIn("não publicada ainda", self.text)

    def test_no_private_key_material(self):
        for marker in PRIVATE_MARKERS:
            self.assertNotIn(marker, self.text)

    def test_no_key_like_value(self):
        self.assertIsNone(re.search(r"[A-Za-z0-9+/]{43}=", self.text))
        self.assertIsNone(re.search(r"\b[0-9a-fA-F]{64}\b", self.text))

    def test_clean_pc_links_to_guide(self):
        self.assertIn("release-verification.md", CLEAN_PC.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
