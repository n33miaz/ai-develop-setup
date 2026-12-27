from __future__ import annotations

import pathlib
import unittest

DOC = pathlib.Path(__file__).resolve().parent.parent / "docs" / "installer.md"
TEST_FILES = [
    pathlib.Path(__file__).resolve().parent.parent / "crates/launcher/tests/installer_apply.rs",
    pathlib.Path(__file__).resolve().parent.parent
    / "crates/launcher/src/update_command_tests/apply.rs",
]


def plan() -> str:
    text = DOC.read_text(encoding="utf-8")
    start = text.index("### Plano de validação: atualização que falha")
    return text[start : text.index("## O que falta", start)]


def row(label: str) -> str:
    return next(line for line in plan().splitlines() if line.startswith(f"| {label} |"))


class InstallerRollbackPlanTests(unittest.TestCase):
    def test_readiness_requires_the_absolute_installed_executable_selected_by_current(self) -> None:
        text = row("Prontidão")
        self.assertIn("caminho absoluto", text)
        self.assertIn(r"versions\<anterior>\ads-launcher.exe", text)
        self.assertIn("`current`", text)

    def test_journal_is_checked_as_effective_history_with_the_initial_one_preserved(self) -> None:
        text = row("Diário")
        self.assertIn("histórico efetivo", text)
        self.assertIn("histórico inicial", text)
        self.assertIn("[anterior, nova, anterior]", text)

    def test_user_state_is_checked_after_the_automatic_rollback(self) -> None:
        self.assertIn("volta automática", plan())

    def test_fixtures_assert_effective_history_and_user_state_after_automatic_rollback(self) -> None:
        integration = TEST_FILES[0].read_text(encoding="utf-8")
        self.assertIn("effective_history(&product), [BUILD, NEXT_BUILD, BUILD]", integration)
        unit = TEST_FILES[1].read_text(encoding="utf-8")
        start = unit.index("fn rolls_back_the_pointer_when_recording_the_activation_fails")
        body = unit[start : unit.index("\n}\n", start)]
        self.assertIn("completion_details", body)
        self.assertIn("synthetic private note", body)
        self.assertIn("profiles/work/settings.json", body)


if __name__ == "__main__":
    unittest.main()
