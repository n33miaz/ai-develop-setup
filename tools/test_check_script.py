import contextlib
import io
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import check_script as cs
import machine_facts as facts
import store_secret as ss

HAS_PS51 = shutil.which("powershell.exe") is not None
BOM = b"\xef\xbb\xbf"


class TempDirTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def script(self, content):
        path = self.root / "case.ps1"
        path.write_bytes(content if isinstance(content, bytes) else content.encode("ascii"))
        return path


class StaticTests(unittest.TestCase):
    def test_ascii_needs_no_bom(self):
        self.assertEqual(cs.non_ascii_findings(b"Get-Date\n"), [])

    def test_non_ascii_without_bom_is_reported_with_its_line(self):
        found = cs.non_ascii_findings("a\nolá\n".encode("utf-8"))
        self.assertEqual([(f["code"], f["line"]) for f in found], [("non-ascii-no-bom", 2)])

    def test_bom_clears_non_ascii(self):
        self.assertEqual(cs.non_ascii_findings(BOM + "olá\n".encode("utf-8")), [])

    def test_defaults_are_parameters(self):
        settings = facts.load_config()["script_check"]
        self.assertEqual(settings["powershell"], "powershell.exe")
        self.assertIn("Read-Host", settings["avoid_commands"])
        self.assertGreater(settings["timeout_seconds"], 0)

    def test_hand_over_line_is_one_line(self):
        line = cs.hand_over_line(Path("x.ps1"), {"powershell": "powershell.exe"})
        self.assertNotIn("\n", line)
        self.assertNotIn("&&", line)

    def test_missing_script_is_refused(self):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(cs.main(["no-such-file.ps1"]), 2)

    def test_config_without_the_table_falls_back_to_defaults(self):
        with tempfile.TemporaryDirectory() as folder:
            config = Path(folder) / "empty.toml"
            config.write_bytes(b"")
            script = Path(folder) / "ok.ps1"
            script.write_bytes(b"Get-Date\n")
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                code = cs.main([str(script), "--config", str(config), "--powershell", str(Path(folder) / "absent.exe")])
        self.assertEqual(code, 2)
        self.assertNotIn("Traceback", err.getvalue())

    def test_wrong_setting_stops_before_the_script_is_read(self):
        cases = {
            "powershell": ("1", '""'),
            "timeout_seconds": ('"60"', "true", "0", "-1", "inf"),
            "avoid_commands": ('"Read-Host"', "[1]", '[""]'),
            "path_parameters": ('"Path"', "[1]", '[""]'),
        }
        self.assertEqual(set(cases), set(facts.load_config()["script_check"]))
        with tempfile.TemporaryDirectory() as folder:
            config = Path(folder) / "config.toml"
            for key, values in cases.items():
                for value in values:
                    with self.subTest(key=key, value=value):
                        config.write_text(f"[script_check]\n{key} = {value}\n", encoding="utf-8")
                        err = io.StringIO()
                        with contextlib.redirect_stderr(err):
                            code = cs.main([str(Path(folder) / "absent.ps1"), "--config", str(config)])
                        self.assertEqual(code, 2)
                        self.assertIn(f"script_check.{key} must be", err.getvalue())

    def test_missing_config_stops_with_its_name(self):
        with tempfile.TemporaryDirectory() as folder:
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                code = cs.main(["absent.ps1", "--config", str(Path(folder) / "absent.toml")])
        self.assertEqual(code, 2)
        self.assertIn("absent.toml could not be read", err.getvalue())
        self.assertEqual(err.getvalue().count("\n"), 1)

    def test_unusable_powershell_is_not_a_pass(self):
        with tempfile.TemporaryDirectory() as folder:
            script = Path(folder) / "ok.ps1"
            script.write_bytes(b"Get-Date\n")
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                code = cs.main([str(script), "--powershell", str(Path(folder) / "absent.exe")])
        self.assertEqual(code, 2)


class ProgramLookupTests(TempDirTest):
    def test_powershell_in_the_current_folder_is_not_run(self):
        script = self.script("Get-Date\n")
        for name in ("current", "trusted"):
            folder = self.root / name
            folder.mkdir()
            (folder / "powershell.exe").write_bytes(b"")
            (folder / "powershell.exe").chmod(0o755)
        settings = facts.load_config()["script_check"]
        path = os.pathsep.join([".", str(self.root / "trusted")])
        answer = subprocess.CompletedProcess([], 0, b"[]", b"")
        with contextlib.chdir(self.root / "current"), \
                mock.patch.dict(os.environ, {"PATH": path}), \
                mock.patch.object(cs.subprocess, "run", return_value=answer) as run:
            self.assertEqual(cs.powershell_findings(script, settings, None), [])
            self.assertEqual(cs.run_like_human(script, settings, None)[0], 0)
        self.assertEqual(
            [call.args[0][0] for call in run.call_args_list],
            [str(self.root / "trusted" / "powershell.exe")] * 2,
        )


@unittest.skipUnless(HAS_PS51, "needs Windows PowerShell 5.1")
class LiveTests(TempDirTest):
    settings = None

    def codes(self, content):
        settings = facts.load_config()["script_check"]
        found = cs.check(self.script(content), settings, facts.human_path())
        self.assertIsNotNone(found)
        return [item["code"] for item in found]

    def test_clean_script_passes(self):
        self.assertEqual(self.codes("Get-ChildItem -Path $PSScriptRoot -Force | Out-Null\n"), [])

    def test_chain_operator_is_a_parse_error(self):
        self.assertEqual(self.codes("Get-Date && Get-Date\n"), ["parse-error"])

    def test_missing_binary(self):
        self.assertEqual(self.codes("NoSuchTool905 --version\n"), ["command-not-found"])

    def test_own_function_is_not_missing(self):
        self.assertEqual(self.codes("function Hello { 1 }\nHello\n"), [])

    def test_invalid_enum_value(self):
        self.assertEqual(
            self.codes("Set-Content -Path $PSScriptRoot -Value 1 -Encoding Bogus\n"),
            ["parameter-value-invalid"],
        )

    def test_missing_parameter(self):
        self.assertEqual(self.codes("'{}' | ConvertFrom-Json -AsHashtable\n"), ["parameter-missing"])

    def test_parameters_are_checked_through_an_alias(self):
        self.assertEqual(self.codes("gc $PSScriptRoot -NoSuchSwitch\n"), ["parameter-missing"])

    def test_read_host_is_avoided(self):
        self.assertEqual(self.codes("Read-Host\n"), ["avoid-command"])

    def test_relative_path(self):
        self.assertEqual(self.codes("Get-Content .\\data.txt\n"), ["relative-path"])

    def test_bare_relative_path_given_to_a_path_parameter(self):
        for line in (
            "Get-Content data.txt",
            "Get-Content -LiteralPath 'sub\\data.txt'",
            "gc data.txt",
            "Get-ChildItem .",
            "Copy-Item $PSScriptRoot -Destination backup",
            "'x' | Out-File out.txt",
            "Start-Process tools\\setup.exe",
        ):
            with self.subTest(line=line):
                self.assertEqual(self.codes(line + "\n"), ["relative-path"])

    def test_each_relative_value_of_a_list_is_reported(self):
        self.assertEqual(self.codes("Get-Content a.txt, b.txt\n"), ["relative-path"] * 2)

    def test_path_that_does_not_follow_the_console_folder_passes(self):
        for line in (
            "Get-Content C:\\data.txt",
            "Get-Content \\\\server\\share\\data.txt",
            "Test-Path HKLM:\\SOFTWARE",
            "Test-Path env:PATH",
            "Get-Content ~\\data.txt",
            "Get-Content \"$PSScriptRoot\\data.txt\"",
            "Start-Process notepad",
            "Start-Process https://example.com/page",
        ):
            with self.subTest(line=line):
                self.assertEqual(self.codes(line + "\n"), [])

    def test_bare_path_after_moving_to_the_script_folder_passes(self):
        for move in ("Set-Location $PSScriptRoot", "Push-Location -Path \"$PSScriptRoot\\..\""):
            with self.subTest(move=move):
                self.assertEqual(self.codes(move + "\nGet-Content data.txt\n"), [])
        self.assertEqual(
            self.codes("Get-Content data.txt\nSet-Location $PSScriptRoot\n"), ["relative-path"]
        )

    def test_path_parameters_are_a_setting(self):
        settings = {**facts.load_config()["script_check"], "path_parameters": []}
        found = cs.check(self.script("Get-Content data.txt\n"), settings, facts.human_path())
        self.assertEqual(found, [])

    def test_required_elevation(self):
        self.assertIn("requires-admin", self.codes("#Requires -RunAsAdministrator\nGet-Date\n"))

    def test_bom_script_with_accents_passes(self):
        self.assertEqual(self.codes(BOM + "Write-Output 'olá'\n".encode("utf-8")), [])

    def test_main_prints_the_hand_over_line_for_a_clean_script(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = cs.main([str(self.script("Get-Date | Out-Null\n"))])
        self.assertEqual(code, 0)
        self.assertIn("-File", out.getvalue().splitlines()[-1])

    def test_run_executes_a_clean_script(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = cs.main([str(self.script("Write-Output 'ran-905'\n")), "--run"])
        self.assertEqual(code, 0)
        self.assertIn("ran-905", out.getvalue())


# Here and not in test_store_secret.py: this is the file the Windows job runs.
@unittest.skipUnless(HAS_PS51, "needs Windows PowerShell 5.1")
class ClipboardScriptTests(unittest.TestCase):
    """The real scripts over stand-ins for the clipboard, which is never touched."""

    def run_script(self, script, data=None):
        settings = {"powershell": facts.find_program("powershell.exe"), "timeout_seconds": 60}
        return ss.run(ss.clipboard_command(script, settings), settings, data)

    def with_number(self, script, number, before=""):
        """`script` with a stand-in for the functions of the Windows clipboard."""
        self.assertEqual(script.count(ss.CLIPBOARD_TYPE), 1)
        stand_in = (
            "class Clip { static [uint32]$Number = %d; static [int]$Busy = 0; static [int]$OnOpen = 0; "
            "static [uint32] GetClipboardSequenceNumber() { return [Clip]::Number } "
            "static [bool] OpenClipboard([IntPtr]$owner) { if ([Clip]::Busy-- -gt 0) { return $false }; "
            "[Clip]::Number += [Clip]::OnOpen; [Console]::Write('open '); return $true } "
            "static [bool] EmptyClipboard() { [Console]::Write('empty '); return $true } "
            "static [bool] CloseClipboard() { [Console]::Write('close '); return $true } }; "
        ) % number
        return stand_in + before + script.replace(ss.CLIPBOARD_TYPE, "$clip = [Clip]; ")

    def clear(self, copy, now, before=""):
        script = self.with_number(ss.CLEAR_IF_SAME, now, before)
        done = self.run_script(script, str(copy).encode("ascii"))
        return done.returncode, done.stdout.strip()

    def read(self, text, number=41, on_first_read=""):
        units = text.encode("utf-16-le", "surrogatepass")
        codes = ",".join(str(int.from_bytes(units[at:at + 2], "little")) for at in range(0, len(units), 2))
        script = "function Get-Clipboard { param([switch]$Raw) %s; -join [char[]]@(%s) }; %s" % (
            on_first_read, codes, ss.READ_CLIPBOARD)
        return self.run_script(self.with_number(script, number))

    def test_clipboard_functions_come_from_windows(self):
        if os.name != "nt":
            self.skipTest("needs user32.dll")
        # Prelink finds each function in the library without calling it.
        done = self.run_script(ss.CLIPBOARD_TYPE + "foreach ($name in 'GetClipboardSequenceNumber', "
                               "'OpenClipboard', 'EmptyClipboard', 'CloseClipboard') "
                               "{ [Runtime.InteropServices.Marshal]::Prelink($clip.GetMethod($name)) }; 'found'")
        self.assertEqual((done.returncode, done.stdout.strip()), (0, b"found"))

    def test_same_copy_is_cleared(self):
        for number in (1, 2**32 - 1):
            with self.subTest(number=number):
                self.assertEqual(self.clear(number, number), (0, b"open empty close"))

    def test_other_copy_is_left(self):
        for now in (42, 40):
            with self.subTest(now=now):
                self.assertEqual(self.clear(41, now), (ss.CHANGED, b"open close"))

    def test_clipboard_without_access_is_not_taken_as_another_copy(self):
        self.assertEqual(self.clear(41, 0), (1, b"open close"))

    def test_copy_made_before_the_clipboard_is_held_is_left(self):
        self.assertEqual(self.clear(41, 41, "[Clip]::OnOpen = 1; "), (ss.CHANGED, b"open close"))

    def test_clipboard_held_by_another_program_is_tried_again_up_to_a_limit(self):
        for busy, result in ((2, (0, b"open empty close")), (10**6, (1, b""))):
            with self.subTest(busy=busy):
                self.assertEqual(self.clear(41, 41, f"[Clip]::Busy = {busy}; "), result)

    def test_text_is_read_unchanged_after_the_number_of_its_copy(self):
        for text in ("", "tok_x\r\n", "\ufeff caf\u00e9 \U0001f511 \ufffd"):
            with self.subTest(text=ascii(text)):
                done = self.read(text)
                self.assertEqual((done.returncode, done.stdout), (0, b"41\n" + text.encode("utf-8")))

    def test_number_is_taken_after_the_program_that_copied_delivers_the_text(self):
        # Windows raises the number when a text that was only promised is delivered.
        deliver = "if (-not $script:given) { $script:given = $true; [Clip]::Number++ }"
        self.assertEqual(self.read("tok_x", on_first_read=deliver).stdout, b"42\ntok_x")

    def test_clipboard_without_a_number_is_not_read(self):
        done = self.read("tok_x", number=0)
        self.assertNotEqual(done.returncode, 0)
        self.assertEqual(done.stdout, b"")

    def test_text_that_utf8_cannot_hold_is_refused(self):
        for text in ("tok_\ud83dxxxx", "tok_xxxx\ud83d", "\udd11tok_xxxx"):
            with self.subTest(text=ascii(text)):
                done, out = self.read(text), io.StringIO()
                self.assertNotEqual(done.returncode, 0)
                self.assertEqual(done.stdout, b"")
                for part in (b"tok_", b"xxxx"):
                    self.assertNotIn(part, done.stderr)
                with contextlib.redirect_stderr(out):
                    code = ss.store("TOKEN", None, None, facts.load_config()["secret"], lambda *_: done)
                self.assertEqual(code, 2)
                self.assertIn("clipboard could not be read", out.getvalue())


if __name__ == "__main__":
    unittest.main()
