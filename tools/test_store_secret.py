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

import machine_facts as facts
import store_secret as ss

VALUE = "tok_" + "x" * 20
COPY = b"41"


def done(code=0, stdout=b"", stderr=b""):
    return subprocess.CompletedProcess([], code, stdout, stderr)


class Fake:
    """Stands in for the clipboard and gh."""

    def __init__(self, clipboard=VALUE, read=None, gh=done(), clear=done()):
        self.read = read or done(stdout=COPY + b"\n" + clipboard.encode("utf-8"))
        self.gh, self.clear = gh, clear
        self.calls = []

    def __call__(self, argv, settings, data=None, git_dir=None):
        self.calls.append((argv, data))
        if argv[-1].endswith(ss.READ_CLIPBOARD):
            return self.read
        if argv[-1].endswith(ss.CLEAR_IF_SAME):
            return self.clear
        return self.gh

    def cleared(self):
        """What each request to clear the clipboard got through stdin."""
        return [data for argv, data in self.calls if argv[-1].endswith(ss.CLEAR_IF_SAME)]

    def sent(self):
        return [(argv, data) for argv, data in self.calls if "secret" in argv]


class StoreTests(unittest.TestCase):
    def store(self, fake, prefix=None, name="TOKEN", **overrides):
        settings = {**facts.load_config()["secret"], **overrides}
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = ss.store(name, "owner/repo", prefix, settings, runner=fake)
        self.assertNotIn(VALUE, out.getvalue())
        return code, out.getvalue()

    def test_value_goes_to_gh_through_stdin_only_and_clipboard_is_cleared(self):
        fake = Fake(clipboard=VALUE + "\r\n")
        self.assertEqual(self.store(fake, prefix="tok_")[0], 0)
        argv, data = fake.sent()[0]
        self.assertEqual(argv, ["gh", "secret", "set", "--repo", "owner/repo", "--", "TOKEN"])
        self.assertEqual(data, VALUE.encode())
        self.assertFalse(any(VALUE in part for call, _ in fake.calls for part in call))
        self.assertTrue(fake.cleared())

    def test_trim_is_a_parameter(self):
        fake = Fake(clipboard=f"\n {VALUE} ")
        self.assertEqual(self.store(fake, trim=False)[0], 0)
        self.assertEqual(fake.sent()[0][1], f"\n {VALUE} ".encode())

    def test_leading_byte_order_mark_is_stored_unchanged(self):
        for trim in (False, True):
            with self.subTest(trim=trim):
                fake = Fake(clipboard="\ufeff" + VALUE)
                self.assertEqual(self.store(fake, trim=trim)[0], 0)
                self.assertTrue(fake.sent()[0][1] == b"\xef\xbb\xbf" + VALUE.encode())

    def test_undecodable_clipboard_is_refused_instead_of_altered(self):
        fake = Fake(read=done(stdout=COPY + b"\n" + VALUE.encode() + b"\xff"))
        code, out = self.store(fake)
        self.assertEqual(code, 2)
        self.assertIn("nothing was stored", out)
        self.assertEqual(fake.sent(), [])

    def test_final_line_break_that_gh_would_drop_is_refused(self):
        for ending in ("\n", "\r\n", "\r"):
            with self.subTest(ending=ending):
                fake = Fake(clipboard=VALUE + ending)
                code, out = self.store(fake, trim=False)
                self.assertEqual(code, 1)
                self.assertIn("line break", out)
                self.assertEqual(fake.sent(), [])
                self.assertFalse(fake.cleared())

    def test_rejected_value_is_not_sent_and_stays_in_the_clipboard(self):
        for clipboard, prefix in (("", None), ("v", None), (VALUE, "other_")):
            with self.subTest(length=len(clipboard), prefix=prefix):
                fake = Fake(clipboard=clipboard)
                self.assertEqual(self.store(fake, prefix=prefix)[0], 1)
                self.assertEqual(fake.sent(), [])
                self.assertFalse(fake.cleared())

    def test_clear_on_failure_is_a_parameter(self):
        fake = Fake(clipboard="v")
        self.store(fake, clear_on_failure=True)
        self.assertTrue(fake.cleared())

    def test_clipboard_is_cleared_in_one_call_by_the_number_of_the_copy(self):
        fake = Fake(clipboard=f" {VALUE}\r\n")
        self.assertEqual(self.store(fake)[0], 0)
        self.assertEqual(len(fake.calls), 3)
        self.assertEqual(fake.cleared(), [COPY])
        self.assertEqual(fake.calls[-1][1], COPY)

    def test_clipboard_that_changed_is_reported_and_left(self):
        for gh, code in ((done(), 0), (done(1), 1), (done(None), ss.UNKNOWN_OUTCOME)):
            with self.subTest(gh=gh.returncode):
                got, out = self.store(Fake(clear=done(ss.CHANGED), gh=gh), clear_on_failure=True)
                self.assertEqual(got, code)
                self.assertIn("changed", out)
                self.assertNotIn("Clipboard cleared", out)

    def test_clipboard_without_text_is_never_cleared(self):
        fake = Fake(clipboard="")
        self.assertEqual(self.store(fake, clear_on_failure=True)[0], 1)
        self.assertFalse(fake.cleared())

    def test_name_that_is_not_a_secret_name_stops_before_the_clipboard_is_read(self):
        for name in ("--help", "-h", "--body=x", "", "1TOKEN", "TO KEN", "TOKEN\n", "TOK\u00c9N"):
            with self.subTest(name=name):
                fake = Fake()
                code, out = self.store(fake, name=name)
                self.assertEqual(code, 2)
                self.assertEqual(fake.calls, [])
                self.assertIn("nothing was stored", out)

    def test_name_that_is_the_secret_is_refused_before_anything_is_sent(self):
        copied = f" {VALUE}\r\n"
        for name, clipboard, prefix, trim, reads in (
            (VALUE, copied, None, True, 1),
            (VALUE.upper(), copied, None, False, 1),
            (VALUE, "other text", "tok_", True, 0),
            (VALUE.upper(), "other text", "Tok_", True, 0),
        ):
            with self.subTest(name=name, prefix=prefix, trim=trim):
                fake = Fake(clipboard=clipboard)
                code, out = self.store(fake, prefix, name, trim=trim, clear_on_failure=True)
                self.assertEqual(code, 2)
                self.assertEqual(len(fake.calls), reads)
                self.assertEqual((fake.sent(), fake.cleared()), ([], []))
                self.assertIn("nothing was stored", out)
                self.assertNotIn("tok_", out.lower())

    def test_gh_error_is_reported_without_the_value(self):
        fake = Fake(gh=done(1, stderr=f"bad {VALUE}".encode()))
        code, out = self.store(fake)
        self.assertEqual(code, 1)
        self.assertIn("bad ***", out)
        self.assertFalse(fake.cleared())

    def test_gh_error_without_text_shows_its_exit_code(self):
        self.assertIn("gh failed (exit code 4)", self.store(Fake(gh=done(4)))[1])

    def test_gh_that_does_not_start_stores_nothing(self):
        code, out = self.store(Fake(gh=None))
        self.assertEqual(code, 1)
        self.assertIn("could not be started; nothing was stored", out)

    def test_gh_timeout_is_reported_as_an_unknown_result(self):
        hang = [sys.executable, "-c", "import sys, time; sys.stdin.buffer.read(); time.sleep(60)"]
        for clear_on_failure in (False, True):
            with self.subTest(clear_on_failure=clear_on_failure):
                fake = Fake(gh=ss.run(hang, {"timeout_seconds": 1}, VALUE.encode()))
                code, out = self.store(fake, clear_on_failure=clear_on_failure)
                self.assertEqual(code, ss.UNKNOWN_OUTCOME)
                self.assertNotIn(code, (0, 1, 2))
                self.assertNotIn("nothing was stored", out)
                self.assertNotIn("Stored", out)
                self.assertIn("may or may not have been stored", out)
                self.assertIn("gh secret list --repo owner/repo", out)
                self.assertEqual(bool(fake.cleared()), clear_on_failure)

    def test_unreadable_clipboard_stores_nothing(self):
        for read in (done(1), done(), None):
            with self.subTest(read=read):
                fake = Fake()
                fake.read = read
                self.assertEqual(self.store(fake)[0], 2)
                self.assertEqual(fake.sent(), [])

    def test_answer_without_a_number_and_a_line_end_stores_nothing(self):
        text = VALUE.encode()
        for answer in (COPY, COPY + text, text, b"\n" + text, b"4x\n" + text, b"-1\n" + text,
                       b" 41\n" + text, COPY + b"\r\n" + text):
            with self.subTest(answer=answer.replace(text, b"text")):
                fake = Fake(read=done(stdout=answer))
                code, out = self.store(fake, clear_on_failure=True)
                self.assertEqual(code, 2)
                self.assertIn("The clipboard could not be read; nothing was stored.", out)
                self.assertEqual(len(fake.calls), 1)

    def test_failed_clear_is_not_reported_as_success(self):
        for clear in (done(1), done(None), None):
            with self.subTest(clear=clear):
                code, out = self.store(Fake(clear=clear))
                self.assertEqual(code, 1)
                self.assertIn("clear it by hand", out)
                self.assertNotIn("Clipboard cleared", out)

    def test_missing_program_stops_before_the_clipboard_is_read(self):
        with mock.patch.object(facts, "find_program", return_value=None), \
                mock.patch.object(ss, "store") as store, \
                contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(ss.main(["TOKEN"]), 2)
        store.assert_not_called()


class SettingsTests(unittest.TestCase):
    def main(self, text):
        """Exit code, output and the settings passed to `store` (None when it was not reached)."""
        out = io.StringIO()
        with tempfile.TemporaryDirectory() as folder:
            config = Path(folder, "config.toml")
            config.write_text(text, encoding="utf-8")
            with mock.patch.object(facts, "find_program", side_effect=lambda name: name), \
                    mock.patch.object(ss, "store", return_value=0) as store, \
                    contextlib.redirect_stderr(out):
                code = ss.main(["TOKEN", "--repo", "owner/repo", "--config", str(config)])
        return code, out.getvalue(), store.call_args and store.call_args.args[3]

    def test_wrong_setting_stops_before_the_clipboard_is_read(self):
        cases = {
            "gh": ("1", '""'),
            "powershell": ("true", '""'),
            "timeout_seconds": ('"60"', "true", "0", "-1", "inf", "nan"),
            "min_length": ('"8"', "true", "8.5", "0"),
            "trim": ('"false"', "0"),
            "clear_on_failure": ('"false"', "1"),
        }
        self.assertEqual(set(cases), set(facts.load_config()["secret"]))
        for key, values in cases.items():
            for value in values:
                with self.subTest(key=key, value=value):
                    code, out, settings = self.main(f"[secret]\n{key} = {value}\n")
                    self.assertEqual(code, 2)
                    self.assertIsNone(settings)
                    self.assertIn(f"secret.{key} must be", out)

    def test_secret_that_is_not_a_table_is_refused(self):
        code, out, settings = self.main('secret = "text"\n')
        self.assertEqual(code, 2)
        self.assertIsNone(settings)
        self.assertIn("[secret] must be a table", out)

    def test_config_that_cannot_be_used_stops_with_its_name(self):
        code, out, settings = self.main("secret = [")
        self.assertEqual(code, 2)
        self.assertIsNone(settings)
        self.assertIn("config.toml could not be read", out)
        self.assertEqual(out.count("\n"), 1)

    def test_valid_settings_reach_the_store(self):
        code, _, settings = self.main("[secret]\ntimeout_seconds = 1.5\ntrim = false\n")
        self.assertEqual(code, 0)
        self.assertEqual((settings["timeout_seconds"], settings["trim"]), (1.5, False))


class ProgramLookupTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        self.trusted, self.current = root / "trusted", root / "current"
        self.trusted.mkdir()
        self.current.mkdir()
        previous = os.getcwd()
        self.addCleanup(os.chdir, previous)
        os.chdir(self.current)
        env = mock.patch.dict(os.environ, {"PATH": os.pathsep.join([".", str(self.trusted)])})
        env.start()
        self.addCleanup(env.stop)
        # When set, Windows itself skips the current folder and would hide the defect.
        os.environ.pop("NoDefaultCurrentDirectoryInExePath", None)

    def echo_program(self, folder, name):
        """A program that prints its stdin back."""
        if os.name == "nt":
            shutil.copyfile(Path(os.environ["SystemRoot"], "System32", "sort.exe"), folder / f"{name}.exe")
        else:
            self.script(folder / name, "#!/bin/sh\ncat\n")

    def script(self, path, text):
        path.write_text(text, encoding="ascii")
        path.chmod(0o755)

    def test_program_in_the_current_folder_never_gets_the_secret(self):
        powershell = "powershell" if os.name == "nt" else "powershell.exe"
        for folder in (self.current, self.trusted):
            self.echo_program(folder, powershell)
        self.echo_program(self.current, "gh")
        # On Windows the trusted gh is a .cmd shim, which only starts through its full path.
        if os.name == "nt":
            self.script(self.trusted / "gh.cmd", "@echo trusted\n")
        else:
            self.script(self.trusted / "gh", "#!/bin/sh\necho trusted\n")
        with mock.patch.object(ss, "store", return_value=0) as store:
            self.assertEqual(ss.main(["TOKEN", "--repo", "owner/repo"]), 0)
        settings = store.call_args.args[3]
        ran = ss.run([settings["gh"]], settings, VALUE.encode())
        self.assertEqual(ran.stdout.strip(), b"trusted")
        for key in ("gh", "powershell"):
            self.assertEqual(Path(settings[key]).parent, self.trusted)

    def test_program_only_in_the_current_folder_is_not_found(self):
        for name in ("gh", "powershell" if os.name == "nt" else "powershell.exe"):
            self.echo_program(self.current, name)
        err = io.StringIO()
        with mock.patch.object(ss, "store") as store, contextlib.redirect_stderr(err):
            self.assertEqual(ss.main(["TOKEN"]), 2)
        store.assert_not_called()
        self.assertIn("gh was not found", err.getvalue())

    def test_child_runs_away_from_the_current_folder_with_an_absolute_path_only(self):
        names = ("PATH", "NODEFAULTCURRENTDIRECTORYINEXEPATH", "GIT_DIR")
        report = f"import os; print(os.getcwd(), *map(os.environ.get, {names}), sep='\\n')"
        ran = ss.run([sys.executable, "-c", report], {"timeout_seconds": 60}, git_dir="chosen")
        folder, path, no_current, git_dir = os.fsdecode(ran.stdout).splitlines()
        self.assertTrue(os.path.samefile(folder, Path(sys.executable).parent))
        self.assertEqual(path, str(self.trusted))
        self.assertEqual((no_current, git_dir), ("1", "chosen"))


@unittest.skipUnless(shutil.which("git"), "needs git")
class CurrentRepositoryTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        env = mock.patch.dict(os.environ, {"GIT_CEILING_DIRECTORIES": str(self.root)})
        env.start()
        self.addCleanup(env.stop)
        for name in ("GIT_DIR", "GH_REPO"):
            os.environ.pop(name, None)

    def main(self, folder):
        """Exit code, output and the call of `store` (None when it was not reached)."""
        out, find = io.StringIO(), facts.find_program
        with contextlib.chdir(folder), contextlib.redirect_stderr(out), \
                mock.patch.object(facts, "find_program", side_effect=lambda name: find(name) or name), \
                mock.patch.object(ss, "store", return_value=0) as store:
            code = ss.main(["TOKEN"])
        return code, out.getvalue(), store.call_args

    def test_repository_of_the_current_folder_is_handed_to_gh(self):
        repository = self.root / "repository"
        inside = repository / "sub"
        inside.mkdir(parents=True)
        subprocess.run(["git", "init", "-q", str(repository)], check=True)
        code, _, call = self.main(inside)
        self.assertEqual(code, 0)
        self.assertTrue(os.path.samefile(call.kwargs["git_dir"], repository / ".git"))

    def test_folder_without_a_repository_stops_before_the_clipboard_is_read(self):
        outside = self.root / "outside"
        outside.mkdir()
        code, out, call = self.main(outside)
        self.assertEqual(code, 2)
        self.assertIsNone(call)
        self.assertIn("use --repo", out)


if __name__ == "__main__":
    unittest.main()
