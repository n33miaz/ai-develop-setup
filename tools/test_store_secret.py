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


def done(code=0, stdout=b"", stderr=b""):
    return subprocess.CompletedProcess([], code, stdout, stderr)


class Fake:
    """Stands in for the clipboard and gh."""

    def __init__(self, clipboard=VALUE, read=None, gh=done(), clear=done()):
        self.read = read or done(stdout=clipboard.encode("utf-8"))
        self.gh, self.clear = gh, clear
        self.calls = []

    def __call__(self, argv, settings, data=None):
        self.calls.append((argv, data))
        if argv[-1].endswith(ss.READ_CLIPBOARD):
            return self.read
        if argv[-1].endswith(ss.CLEAR_CLIPBOARD):
            return self.clear
        return self.gh

    def cleared(self):
        return any(argv[-1].endswith(ss.CLEAR_CLIPBOARD) for argv, _ in self.calls)

    def sent(self):
        return [(argv, data) for argv, data in self.calls if "secret" in argv]


class StoreTests(unittest.TestCase):
    def store(self, fake, prefix=None, **overrides):
        settings = {**facts.load_config()["secret"], **overrides}
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = ss.store("TOKEN", "owner/repo", prefix, settings, runner=fake)
        self.assertNotIn(VALUE, out.getvalue())
        return code, out.getvalue()

    def test_value_goes_to_gh_through_stdin_only_and_clipboard_is_cleared(self):
        fake = Fake(clipboard=VALUE + "\r\n")
        self.assertEqual(self.store(fake, prefix="tok_")[0], 0)
        argv, data = fake.sent()[0]
        self.assertEqual(argv, ["gh", "secret", "set", "TOKEN", "--repo", "owner/repo"])
        self.assertEqual(data, VALUE.encode())
        self.assertFalse(any(VALUE in part for call, _ in fake.calls for part in call))
        self.assertTrue(fake.cleared())

    def test_trim_is_a_parameter(self):
        fake = Fake(clipboard=f"\n {VALUE} ")
        self.assertEqual(self.store(fake, trim=False)[0], 0)
        self.assertEqual(fake.sent()[0][1], f"\n {VALUE} ".encode())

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

    def test_gh_error_is_reported_without_the_value(self):
        fake = Fake(gh=done(1, stderr=f"bad {VALUE}".encode()))
        code, out = self.store(fake)
        self.assertEqual(code, 1)
        self.assertIn("bad ***", out)
        self.assertFalse(fake.cleared())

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
                self.assertEqual(code, 1)
                self.assertNotIn("nothing was stored", out)
                self.assertIn("may or may not have been stored", out)
                self.assertIn("gh secret list --repo owner/repo", out)
                self.assertEqual(fake.cleared(), clear_on_failure)

    def test_unreadable_clipboard_stores_nothing(self):
        fake = Fake(read=done(1))
        self.assertEqual(self.store(fake)[0], 2)
        self.assertEqual(fake.sent(), [])

    def test_failed_clear_is_not_reported_as_success(self):
        code, out = self.store(Fake(clear=done(1)))
        self.assertEqual(code, 1)
        self.assertIn("clear it by hand", out)

    def test_missing_program_stops_before_the_clipboard_is_read(self):
        with mock.patch.object(facts, "find_program", return_value=None), \
                mock.patch.object(ss, "store") as store, \
                contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(ss.main(["TOKEN"]), 2)
        store.assert_not_called()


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
            self.assertEqual(ss.main(["TOKEN"]), 0)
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


if __name__ == "__main__":
    unittest.main()
