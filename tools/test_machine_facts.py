import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import machine_facts as facts

EXT = ".exe" if os.name == "nt" else ""
GOLDEN = Path(__file__).resolve().parent.parent / "crates/core/tests/golden/machine-facts.json"


def make_tool(folder, name):
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / (name + EXT)
    path.write_bytes(b"")
    path.chmod(0o755)
    return str(path)


def fake_probe(answers):
    def probe(argv, _timeout):
        joined = " ".join(argv)
        return next((answer for key, answer in answers.items() if key in joined), None)

    return probe


class TempDirTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)


class BinaryTests(TempDirTest):
    def test_groups_names_by_who_resolves_them(self):
        shared, agent, human = (self.root / n for n in ("shared", "agent", "human"))
        make_tool(shared, "git")
        make_tool(agent, "sed")
        make_tool(agent, "python")
        make_tool(human, "python")
        make_tool(human, "winget")
        lines = facts.binary_lines(
            ["git", "sed", "python", "winget", "absent"],
            [str(agent), str(shared)],
            [str(human), str(shared)],
            [EXT],
        )
        self.assertEqual(
            lines,
            [
                "- agent only: sed",
                "- both, but a different file: python",
                "- human only: winget",
                "- not found: absent",
                "- both: git",
            ],
        )

    def test_unknown_human_path_reports_only_presence(self):
        make_tool(self.root, "git")
        lines = facts.binary_lines(["git", "absent"], [str(self.root)], None, [EXT])
        self.assertEqual(lines, ["- not found: absent", "- found: git"])

    def test_relative_path_entries_are_ignored(self):
        value = os.pathsep.join([".", "tools", "", '"%s"' % self.root])
        self.assertEqual(facts.split_path(value), [str(self.root)])

    def test_path_from_the_root_of_the_current_drive_is_not_absolute_on_windows(self):
        with mock.patch.object(os, "name", "nt"), \
                mock.patch.object(facts, "resolve", side_effect=lambda base, folders, exts: folders):
            kept = [r"C:\tools", "C:/tools", r"\\server\share\bin"]
            self.assertEqual(facts.split_path(";".join([r"\tools", "/tools", "C:tools", *kept]), ";"), kept)
            self.assertIsNone(facts.find_program("/tools/gh"))
            self.assertEqual(facts.find_program("C:/tools/gh"), ["C:/tools"])

    def test_program_is_looked_up_only_in_absolute_path_entries(self):
        current, trusted = self.root / "current", self.root / "trusted"
        make_tool(current / "sub", "gh")
        make_tool(current, "gh")
        expected = make_tool(trusted, "gh")
        path = os.pathsep.join(["", ".", "sub", str(trusted)])
        with contextlib.chdir(current), mock.patch.dict(os.environ, {"PATH": path}):
            for name in ("gh", "gh" + EXT, expected):
                with self.subTest(name=name):
                    self.assertEqual(os.path.normcase(facts.find_program(name)), os.path.normcase(expected))
            for name in (os.path.join("sub", "gh"), os.path.join(".", "gh"), "absent", str(self.root / "gh"), ""):
                with self.subTest(name=name):
                    self.assertIsNone(facts.find_program(name))

    def test_empty_name_does_not_match_a_file_named_as_an_extension(self):
        (self.root / ".exe").write_bytes(b"")
        (self.root / ".exe").chmod(0o755)
        with mock.patch.dict(os.environ, {"PATH": str(self.root)}), \
                mock.patch.object(facts, "extensions", return_value=[".exe"]):
            for name in ("", str(self.root) + os.sep):
                with self.subTest(name=name):
                    self.assertIsNone(facts.find_program(name))

    def test_git_bash_is_found_next_to_git(self):
        git = make_tool(self.root / "cmd", "git")
        (self.root / "bin").mkdir()
        bash = self.root / "bin" / "bash.exe"
        bash.write_bytes(b"")
        found = facts.find_git_bash([os.path.dirname(git)], [EXT])
        self.assertEqual(Path(found), bash.resolve())


class SheetTests(TempDirTest):
    def build(self, windows, human, answers):
        config = facts.load_config()
        bash = self.root / "bash.exe"
        bash.write_bytes(b"")
        bash.chmod(0o755)
        config["sheet"]["git_bash"] = str(bash)
        return facts.build_lines(
            config,
            windows=windows,
            agent=[str(self.root)],
            human=human,
            today="2000-01-02",
            probe=fake_probe(answers),
        )

    def test_windows_sheet_reports_live_answers_without_paths(self):
        make_tool(self.root, "powershell")
        with mock.patch.object(facts, "extensions", return_value=[EXT]):
            lines = self.build(
                True,
                [],
                {
                    "NoProfile": "5.1.1 ibm850",
                    "ads-probe": "X:/somewhere/ads-probe",
                    "BASH_VERSION": "5.2.0",
                    "stdout.encoding": "cp1252",
                },
            )
        sheet = "\n".join(lines)
        self.assertIn("- Windows PowerShell: 5.1.1, writes ibm850 to a pipe", lines)
        self.assertIn("- pwsh: not found", lines)
        self.assertIn("rewritten to a Windows path", sheet)
        self.assertIn("piped stdout: cp1252", sheet)
        self.assertIn("- PATH entries only the agent has: 1", lines)
        self.assertIn("## Traps", lines)
        self.assertNotIn(str(self.root), sheet)
        self.assertNotIn("somewhere", sheet)

    def test_configured_git_bash_is_looked_up_like_the_other_programs(self):
        expected = make_tool(self.root / "trusted", "bash")
        current = self.root / "current"
        make_tool(current, "bash")
        config = facts.load_config()
        probed = []
        path = os.pathsep.join([".", str(self.root / "trusted")])
        with contextlib.chdir(current), mock.patch.dict(os.environ, {"PATH": path}):
            for chosen in ("bash", os.path.join(".", "bash")):
                config["sheet"]["git_bash"] = chosen
                facts.build_lines(
                    config, windows=True, agent=[], human=None, today="2000-01-02",
                    probe=lambda argv, _timeout: probed.append(argv[0]),
                )
        ran = {os.path.normcase(program) for program in probed if program != sys.executable}
        self.assertEqual(ran, {os.path.normcase(expected)})

    def test_unchanged_probe_argument_means_no_conversion(self):
        lines = facts.git_bash_lines("bash", 1, fake_probe({"ads-probe": "/ads-probe"}))
        self.assertTrue(lines[1].endswith("kept as typed"))

    def test_failed_checks_are_unknown(self):
        lines = self.build(True, None, {})
        self.assertIn("- Git Bash: unknown", lines)
        self.assertIn("- Git Bash `/x` arguments to Windows programs: unknown", lines)
        self.assertIn("- human console PATH: unknown", lines)

    def test_posix_sheet_skips_windows_traps(self):
        self.assertNotIn("## Traps", self.build(False, None, {}))

    def test_every_default_trap_has_a_source_and_a_date(self):
        for trap in facts.load_config()["traps"]:
            self.assertTrue(trap["text"] and trap["source"])
            self.assertRegex(trap["date"], r"^\d{4}-\d{2}-\d{2}$")


class RenderTests(unittest.TestCase):
    def test_text_under_the_cap_is_whole(self):
        self.assertEqual(facts.render(["a", "b"], 4), "a\nb\n")

    def test_cap_drops_whole_lines_and_marks_the_cut(self):
        text = facts.render(["first", "x" * 100, "short"], 40)
        self.assertEqual(text, "first\n%s\n" % facts.OMITTED)
        self.assertLessEqual(len(text.encode("utf-8")), 40)


class ComposeTests(TempDirTest):
    def setUp(self):
        super().setUp()
        self.sheet = self.root / "sheet.md"
        self.sheet.write_bytes(b"# Machine facts\n- one\n- two\n")

    def compose(self, kind, prompt=b"Do the task.\n", sheet=None, options=(), config=None):
        argv = ["compose", "--kind", kind, "--sheet", str(sheet or self.sheet), *options]
        if config is not None:
            path = self.root / "config.toml"
            path.write_text(config, encoding="utf-8")
            argv += ["--config", str(path)]
        stdin, stdout = io.TextIOWrapper(io.BytesIO(prompt)), io.TextIOWrapper(io.BytesIO())
        with mock.patch.object(sys, "stdin", stdin), mock.patch.object(sys, "stdout", stdout):
            self.assertEqual(facts.main(argv), 0)
        return stdout.buffer.getvalue()

    def test_composition_matches_the_cases_shared_with_the_core(self):
        for case in json.loads(GOLDEN.read_text(encoding="utf-8")):
            with self.subTest(case["name"]):
                sheet = self.root / "absent.md"
                if case["sheet"] is not None:
                    sheet = self.sheet
                    sheet.write_bytes(case["sheet"].encode())
                config = "[sheet]\nmax_bytes = %d\n[prompt]\ninject = %s\n" % (
                    case["max_bytes"], json.dumps(case["inject"]))
                out = self.compose(case["kind"], case["prompt"].encode(), sheet, config=config)
                self.assertEqual(out.decode(), case["expected"].replace("{sheet}", str(sheet)))

    def test_executor_prompt_gets_the_full_block(self):
        self.assertEqual(self.compose("executor"), b"Do the task.\n\n# Machine facts\n- one\n- two\n")

    def test_coordination_prompt_gets_a_one_line_pointer(self):
        pointer = facts.POINTER % self.sheet
        self.assertNotIn("\n", pointer)
        self.assertEqual(self.compose("coordination"), ("Do the task.\n\n%s\n" % pointer).encode())

    def test_block_is_cut_on_whole_lines(self):
        self.sheet.write_text("first\n%s\nshort\n" % ("x" * 100), encoding="utf-8")
        out = self.compose("executor", options=["--max-bytes", "40"])
        self.assertEqual(out, ("Do the task.\n\nfirst\n%s\n" % facts.OMITTED).encode())

    def test_missing_or_empty_sheet_leaves_the_prompt_untouched(self):
        empty = self.root / "empty.md"
        empty.write_bytes(b"")
        prompt = b"Keep\r\nthese bytes \xff"
        for sheet in (self.root / "absent.md", empty):
            for kind in ("executor", "coordination"):
                with self.subTest(sheet=sheet.name, kind=kind):
                    self.assertEqual(self.compose(kind, prompt, sheet), prompt)

    def test_setting_switches_injection_off(self):
        config = "[sheet]\nmax_bytes = 1600\n[prompt]\ninject = false\n"
        for kind in ("executor", "coordination"):
            with self.subTest(kind=kind):
                self.assertEqual(self.compose(kind, config=config), b"Do the task.\n")

    def test_injection_is_on_by_default(self):
        self.assertIs(facts.load_config()["prompt"]["inject"], True)
        self.assertIn(b"- one", self.compose("executor", config="[sheet]\nmax_bytes = 1600\n"))

    def test_setting_that_is_not_a_boolean_is_refused(self):
        config = '[sheet]\nmax_bytes = 1600\n[prompt]\ninject = "false"\n'
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.compose("executor", config=config)


class MainTests(TempDirTest):
    def refusal(self, config, *options):
        """What `main` says when it refuses `config`."""
        path = self.root / "config.toml"
        path.write_text(config, encoding="utf-8")
        err = io.StringIO()
        with contextlib.redirect_stderr(err), mock.patch.object(facts, "build_lines") as build, \
                self.assertRaises(SystemExit) as stop:
            facts.main([*options, "--config", str(path)])
        build.assert_not_called()
        self.assertEqual(stop.exception.code, 2)
        return err.getvalue()

    def test_every_default_setting_has_a_rule(self):
        tables = {name: set(table) for name, table in facts.load_config().items() if name != "traps"}
        self.assertEqual({name: set(rules) for name, rules in facts.SETTING_RULES.items()}, tables)

    def test_wrong_setting_is_refused_before_the_checks(self):
        for table, key, values in (
            ("sheet", "max_bytes", ('"1600"', "true", "0", "-1", "1.5")),
            ("sheet", "timeout_seconds", ('"10"', "true", "0", "nan")),
            ("sheet", "git_bash", ("false",)),
            ("binaries", "names", ('"git"', "[1]", '[""]')),
        ):
            for value in values:
                with self.subTest(table=table, key=key, value=value):
                    self.assertIn(f"{table}.{key} must be", self.refusal(f"[{table}]\n{key} = {value}\n"))
        self.assertIn("[sheet] must be a table", self.refusal('sheet = "text"\n'))
        for traps in ('traps = "text"\n', "traps = [1]\n"):
            with self.subTest(traps=traps):
                self.assertIn("config.toml: traps must be", self.refusal(traps))

    def test_wrong_trap_is_refused_with_its_file_and_key(self):
        valid = {"os": '"any"', "text": '"t"', "source": '"s"', "date": '"d"'}
        cases = [(key, value) for key in valid for value in (None, "1", "false", '""', "[]")]
        for key, value in [*cases, ("os", '"linux"')]:
            trap = {**valid, key: value}
            lines = [f"{name} = {text}" for name, text in trap.items() if text is not None]
            with self.subTest(key=key, value=value):
                out = self.refusal("\n".join(["[[traps]]", *lines]))
                self.assertIn(f"config.toml: traps.{key} must be", out)

    def test_smallest_cap_holds_the_mark_of_the_cut(self):
        smallest = len(facts.OMITTED) + 1
        self.assertIn(f"at least {smallest}", self.refusal("", "--max-bytes", str(smallest - 1)))
        path = self.root / "config.toml"
        self.assertEqual(facts.load_table(path, "sheet", max_bytes=smallest)["max_bytes"], smallest)
        self.assertEqual(len(facts.render(["x" * 100], smallest).encode("utf-8")), smallest)

    def test_config_that_cannot_be_read_or_parsed_is_refused_with_its_name(self):
        cases = {"absent.toml": None, "folder.toml": None, "broken.toml": b"traps = [", "bytes.toml": b"\xff"}
        (self.root / "folder.toml").mkdir()
        for name, content in cases.items():
            path = self.root / name
            if content is not None:
                path.write_bytes(content)
            for load in (lambda: facts.load_table(path, "sheet"), lambda: facts.load_traps(path)):
                with self.subTest(name=name), self.assertRaises(ValueError) as stop:
                    load()
                self.assertRegex(str(stop.exception), rf"{name} could not be read: [^\n]+$")
        for options in ([], ["compose", "--kind", "executor", "--sheet", "absent.md"]):
            err = io.StringIO()
            with self.subTest(options=options), contextlib.redirect_stderr(err), \
                    self.assertRaises(SystemExit) as stop:
                facts.main([*options, "--config", str(self.root / "absent.toml")])
            self.assertEqual(stop.exception.code, 2)
            self.assertIn("absent.toml could not be read", err.getvalue())

    def test_compose_refuses_a_wrong_cap_before_the_prompt_is_read(self):
        with mock.patch.object(sys, "stdin", None):
            out = self.refusal(
                "[sheet]\nmax_bytes = 0\n", "compose", "--kind", "executor", "--sheet", "absent.md")
        self.assertIn("sheet.max_bytes must be", out)

    def test_out_writes_the_sheet_with_the_requested_binaries(self):
        out = self.root / "sheet.md"
        with mock.patch.object(facts, "build_lines", wraps=lambda config, **_: config["binaries"]["names"]):
            self.assertEqual(facts.main(["--out", str(out), "--binary", "one", "--binary", "two"]), 0)
        self.assertEqual(out.read_bytes(), b"one\ntwo\n")

    def test_zero_cap_is_refused(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            facts.main(["--max-bytes", "0"])


if __name__ == "__main__":
    unittest.main()
