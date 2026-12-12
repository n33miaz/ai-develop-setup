"""Every installed rule says what enforces it, and what it names exists."""

import tomllib
import unittest

from check_deps import ROOT


TEMPLATE = ROOT / "defaults/instructions/common.md"
MAP = ROOT / "defaults/instructions/enforcement.toml"
KEYS = {"anchor", "mechanism", "parameter", "default", "test", "gap"}
REQUIRED = (
    "Nunca rode exclusão recursiva",
    "Nenhum nome de pessoa",
    "{{authorship_rule}}",
    "O papel vem de quem abriu a sessão",
    "Coordenador:",
    "Executor:",
    "Auditoria:",
    "Tarefa avulsa:",
    "Carregue skill, plugin ou conector",
    "conferência de rotina",
    "vira script",
    "Orçamento de contexto",
    "sessão nova",
    "compactação",
)


def bullets(text):
    return [line[2:] for line in text.splitlines() if line.startswith("- ")]


def missing_required(template):
    rules = bullets(template)
    return [phrase for phrase in REQUIRED if not any(phrase in r for r in rules)]


def unmapped(template, entries):
    """Rules without exactly one entry, and entries without exactly one rule."""
    rules = bullets(template)
    wrong = [r for r in rules if sum(e["anchor"] in r for e in entries) != 1]
    wrong += [
        e["anchor"] for e in entries if sum(e["anchor"] in r for r in rules) != 1
    ]
    return wrong


def absent(reference):
    """A "path" or "path::name" that is not in the repository."""
    path, _, name = reference.partition("::")
    file = ROOT / path
    if not file.is_file():
        return True
    return bool(name) and name not in file.read_text(encoding="utf-8")


def problems(entry):
    found = sorted(set(entry) - KEYS)
    mechanisms = entry.get("mechanism", [])
    tests = entry.get("test", [])
    found += [ref for ref in mechanisms + tests if absent(ref)]
    gap = entry.get("gap", "")
    if not gap:
        found.append("no gap")
    if (not mechanisms) != (gap == "text only"):
        found.append('"text only" is exactly for rules without mechanism')
    if not mechanisms and (tests or "parameter" in entry):
        found.append("test or parameter without mechanism")
    if ("parameter" in entry) != ("default" in entry):
        found.append("parameter and default go together")
    elif "parameter" in entry:
        path, _, key = entry["parameter"].partition("::")
        value = tomllib.loads((ROOT / path).read_text(encoding="utf-8"))
        for part in key.split("."):
            value = value.get(part) if isinstance(value, dict) else None
        if value != entry["default"]:
            found.append(f"default of {key} is {value!r}")
    return found


class EnforcementMapTests(unittest.TestCase):
    def setUp(self):
        self.template = TEMPLATE.read_text(encoding="utf-8")
        self.entries = tomllib.loads(MAP.read_text(encoding="utf-8"))["rule"]

    def test_the_required_rules_are_in_the_template(self):
        self.assertEqual(missing_required(self.template), [])

    def test_every_rule_has_one_entry(self):
        self.assertEqual(unmapped(self.template, self.entries), [])

    def test_everything_the_map_names_exists(self):
        for entry in self.entries:
            with self.subTest(entry["anchor"]):
                self.assertEqual(problems(entry), [])

    def test_a_missing_mechanism_or_rule_is_reported(self):
        for reference in ("tools/no_such_guard.py", "tools/check_deps.py::no_" + "guard"):
            entry = {"anchor": "x", "mechanism": [reference], "gap": "x"}
            self.assertEqual(problems(entry), [reference])
        without = self.template.replace("- Auditoria:", "Auditoria:")
        self.assertEqual(missing_required(without), ["Auditoria:"])
        self.assertEqual(unmapped(without, self.entries), ["Auditoria: só leitura"])


if __name__ == "__main__":
    unittest.main()
