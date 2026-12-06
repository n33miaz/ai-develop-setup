"""Checks that the installer troubleshooting guide exists and keeps its required sections."""

import re
import unittest
from pathlib import Path

DOC = Path(__file__).resolve().parent.parent / "docs" / "installer-troubleshooting.md"

REQUIRED = [
    "installer-apply.jsonl",
    "package blocked, nothing was changed",
    "--rollback-apply --dry-run",
    "--rollback-apply --consent",
    "Revisão antes de compartilhar",
]

PERSONAL_PATTERNS = [
    (r"[\w.+-]+@[\w-]+\.[\w.]+", "e-mail address"),
    (r"(?i)[a-z]:\\users\\(?!<)[^\\\s]+", "user profile path"),
    (r"(?i)/(?:home|users)/(?!<)[^/\s]+", "user home path"),
    (r"(?i)\b(?:ghp_|github_pat_|sk-)[\w-]{10,}", "token"),
]

FORBIDDEN_TERMS = [
    "co-authored-by",
    "generated with",
    "claude",
    "anthropic",
    "openai",
    "codex",
]


class InstallerTroubleshootingDoc(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text = DOC.read_text(encoding="utf-8") if DOC.is_file() else ""

    def test_exists(self):
        self.assertTrue(DOC.is_file(), f"missing {DOC}")

    def test_required_sections(self):
        for item in REQUIRED:
            with self.subTest(item=item):
                self.assertIn(item, self.text)

    def test_size_limits_point_to_launcher_defaults(self):
        self.assertIn("defaults/launcher.toml", self.text)
        for key in ("package_max_file_bytes", "package_max_total_bytes"):
            with self.subTest(key=key):
                line = next(l for l in self.text.splitlines() if key in l)
                self.assertNotIn("defaults/installer.toml", line)
                self.assertIn("defaults/launcher.toml", line)
        self.assertIn("padrões embutidos", self.text)

    def test_resume_is_scoped_to_installer_apply(self):
        section = self.text.split("### Retomar depois de uma interrupção", 1)[1]
        section = section.split("\n## ", 1)[0]
        self.assertIn("só vale para `--installer-apply`", section)
        self.assertIn("already current; nothing was changed", section)
        self.assertIn("version already installed without a pending activation", section)
        self.assertIn("--update --dry-run", section)

    def test_no_personal_data(self):
        for pattern, label in PERSONAL_PATTERNS:
            with self.subTest(label=label):
                self.assertIsNone(re.search(pattern, self.text), label)

    def test_no_forbidden_terms(self):
        lowered = self.text.lower()
        for term in FORBIDDEN_TERMS:
            with self.subTest(term=term):
                self.assertNotIn(term, lowered)


if __name__ == "__main__":
    unittest.main()
