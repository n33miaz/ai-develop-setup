"""Keep the C1 exception for instructions files narrow and recorded."""

import re
import unittest

from check_deps import ROOT


ADR_DIR = ROOT / "docs/adr"
ADR = "0031-managed-instructions-block-exception.md"


class InstructionsExceptionTests(unittest.TestCase):
    def test_c1_keeps_the_prohibition_and_points_to_the_exception(self):
        rules = (ROOT / "AGENTS.md").read_text(encoding="utf-8")
        c1 = next(line for line in rules.splitlines() if line.startswith("- C1:"))

        self.assertIn("nunca abre, lista nem confere arquivos dentro dela", c1)
        self.assertIn("docs/adr/" + ADR, c1)

    def test_the_record_keeps_its_limits(self):
        text = (ADR_DIR / ADR).read_text(encoding="utf-8")
        targets = re.findall(r"^ +\| [^|]+ \| `([^`]+\.md)` \|", text, flags=re.M)

        self.assertEqual(targets, ["CLAUDE.md", "AGENTS.md", "GEMINI.md"])
        for limit in (
            "<!-- ads:begin instructions vN -->",
            "<!-- ads:end -->",
            ".antes-AAAA-MM-DD",
            "Continua proibido listar a pasta",
            "## Condição de reversão",
        ):
            self.assertIn(limit, text)

    def test_every_record_is_indexed_once(self):
        records = sorted(p.name for p in ADR_DIR.glob("[0-9]*.md"))
        index = (ADR_DIR / "README.md").read_text(encoding="utf-8")
        linked = re.findall(r"^\| \[\d{4}\]\(([^)]+)\)", index, flags=re.M)
        numbers = [name[:4] for name in records]

        self.assertEqual(linked, records)
        self.assertEqual(len(numbers), len(set(numbers)))


if __name__ == "__main__":
    unittest.main()
