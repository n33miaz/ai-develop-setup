"""Tests of `bootstrap.ps1`: the repository files around the script: workflow, doc and defaults."""
from __future__ import annotations

import re
import unittest

from bootstrap_testkit import DEFAULTS, ROOT, BootstrapCase


class BootstrapTests(BootstrapCase):
    def test_workflow_triggers_cover_the_bootstrap_files(self) -> None:
        text = (ROOT / ".github" / "workflows" / "clean-pc.yml").read_text(encoding="utf-8")
        for path in ("tools/bootstrap.ps1", "tools/bootstrap_testkit.py", "tools/test_bootstrap_*.py",
                     "docs/installer.md"):
            self.assertIn(f'- "{path}"', text)

    def test_doc_marks_the_launcher_hash_optional_for_check(self) -> None:
        text = (ROOT / "docs" / "installer.md").read_text(encoding="utf-8")
        self.assertIn("[-LauncherSha256 <hash>]", text)

    def test_workflow_filter_lists_each_path_once(self) -> None:
        text = (ROOT / ".github" / "workflows" / "clean-pc.yml").read_text(encoding="utf-8")
        paths = re.findall(r'(?m)^\s+- "([^"]+)"$', text)
        self.assertEqual(len(paths), len(set(paths)), paths)


class BootstrapDefaultsTests(unittest.TestCase):
    def test_every_bootstrap_key_has_a_default_and_an_explanation(self) -> None:
        lines = DEFAULTS.read_text(encoding="utf-8").splitlines()
        for key in ("bootstrap_source", "bootstrap_mode", "bootstrap_max_asset_bytes",
                    "bootstrap_max_entries", "bootstrap_max_extracted_bytes"):
            index = next(i for i, line in enumerate(lines) if line.startswith(f"{key} = "))
            self.assertTrue(lines[index - 1].startswith("#") or lines[index - 2].startswith("#"), key)
        self.assertIn('bootstrap_mode = "check"', lines)


if __name__ == "__main__":
    unittest.main()
