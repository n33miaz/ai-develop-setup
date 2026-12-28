"""Registry and optional feature conditions against fake probes, and the options of the new checks."""

import contextlib
import io
import subprocess
import sys
import types
import unittest
from unittest import mock

import inbox
import inbox_windows
from inbox_testkit import InboxCase


class FakeRegistry(types.ModuleType):
    HKEY_CURRENT_USER = "hkcu"
    KEY_QUERY_VALUE, KEY_WOW64_64KEY, KEY_WOW64_32KEY = 1, 256, 512
    REG_SZ, REG_EXPAND_SZ, REG_BINARY, REG_DWORD, REG_QWORD = 1, 2, 3, 4, 11

    def __init__(self):
        super().__init__("winreg")
        self.values, self.error, self.opened = {}, None, []

    def OpenKey(self, hive, subkey, reserved, access):
        self.opened.append((hive, subkey, access))
        if self.error:
            raise self.error
        return contextlib.nullcontext(subkey)

    def QueryValueEx(self, subkey, name):
        if (subkey, name) not in self.values:
            raise FileNotFoundError
        return self.values[subkey, name]


class WindowsCase(InboxCase):
    def setUp(self):
        super().setUp()
        patch = mock.patch.object(inbox_windows, "supported", return_value=True)
        self.supported = patch.start()
        self.addCleanup(patch.stop)

    def assert_left_open(self, reason):
        closed, warnings, failed = inbox.run_checks(self.config)
        self.assertEqual((closed, failed), ([], 1))
        self.assertIn("check of item 1 failed: state unknown: ", warnings[0])
        self.assertIn(reason, warnings[0])
        self.assertEqual(self.states(), {"wait": "open"})


class RegistryChecks(WindowsCase):
    def setUp(self):
        super().setUp()
        self.winreg = FakeRegistry()
        patch = mock.patch.dict(sys.modules, {"winreg": self.winreg})
        patch.start()
        self.addCleanup(patch.stop)

    def test_met_and_not_met(self):
        for data, value, met in (
            (None, ("x", 3), True),
            ("on", ("on", 1), True),
            ("on", ("off", 1), False),
            ("0x10", (16, 4), True),
            ("1", (0, 11), False),
            ("yes", (1, 4), False),
        ):
            with self.subTest(data=data, value=value):
                self.winreg.values = {}
                ident = self.add("wait", registry=("HKEY_CURRENT_USER\\Software\\Demo", "Flag", data))
                self.assertEqual(inbox.run_checks(self.config), ([], [], 0))
                self.winreg.values = {("Software\\Demo", "Flag"): value}
                self.assertEqual(inbox.run_checks(self.config), ([ident] if met else [], [], 0))
                if not met:
                    inbox.finish(self.config, ident, "dropped")
        self.assertEqual(self.winreg.opened[0], ("hkcu", "Software\\Demo", 257))

    def test_unevaluable(self):
        self.add("wait", registry=("HKCU:\\Software\\Demo", "Flag", "1"))
        self.winreg.error = PermissionError("Access is denied")
        self.assert_left_open("Access is denied")
        self.winreg.error = None
        self.winreg.values = {("Software\\Demo", "Flag"): (b"1", 3)}
        self.assert_left_open("cannot be compared")
        self.supported.return_value = False
        self.assert_left_open("only available on Windows")

    def test_invalid_and_credential_like_values_are_refused(self):
        for key, name in (("Software\\Demo", "a"), ("HKCU", "a"), ("HKCU\\a\\\\b", "a"), ("HKCU\\Demo", "ApiToken")):
            with self.subTest(key=key, name=name), self.assertRaises(inbox.InboxError):
                self.add("wait", registry=(key, name))
        self.assertTrue(inbox.passes({"path": str(self.folder)}, self.config))
        self.assertFalse(inbox.passes({"registry": "HKCU\\Demo", "value": "Password_Secret"}, self.config))
        self.assertEqual(self.winreg.opened, [])


class FeatureChecks(WindowsCase):
    def setUp(self):
        super().setUp()
        patch = mock.patch.object(inbox_windows.subprocess, "run")
        self.run = patch.start()
        self.addCleanup(patch.stop)
        self.add("wait", feature=("Demo-Feature",))

    def answer(self, stdout=b"", code=0, stderr=b""):
        self.run.return_value = subprocess.CompletedProcess([], code, stdout, stderr)

    def test_met_and_not_met(self):
        for state in (b"2\r\n", b"3\r\n"):
            self.answer(state)
            self.assertEqual(inbox.run_checks(self.config), ([], [], 0))
        self.answer(b"1\r\n")
        self.assertEqual(inbox.run_checks(self.config), ([1], [], 0))
        self.assertEqual(self.run.call_args.kwargs["input"], b"Demo-Feature")
        self.assertNotIn("Demo-Feature", " ".join(self.run.call_args.args[0]))

    def test_unevaluable(self):
        for state in (b"4", b"missing", b""):
            self.answer(state)
            self.assert_left_open("does not report")
        self.answer(code=1, stderr=b"Access denied")
        self.assert_left_open("Access denied")
        self.run.side_effect = subprocess.TimeoutExpired("powershell", 30)
        self.assert_left_open("took more than 30 s")
        self.run.side_effect = OSError("missing")
        self.assert_left_open("did not start")
        self.supported.return_value = False
        self.assert_left_open("only available on Windows")


class CommandLine(InboxCase):
    def run_main(self, *arguments):
        options = []
        for name, path in self.paths.items():
            options += ["--" + name, str(path)]
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return inbox.main(options + ["add", "wait", *arguments])

    def test_options_build_the_stored_checks(self):
        self.assertEqual(self.run_main("--check-label", "o/r#1", "bug"), 0)
        self.assertEqual(self.run_main("--check-milestone-closed", "o/r#2"), 0)
        self.assertEqual(self.run_main("--check-registry-key", "HKLM\\A", "--check-registry-value", "B"), 0)
        self.assertEqual(self.run_main("--check-feature", "Demo"), 0)
        checks = [item["check"] for item in inbox.snapshot(self.config)[0]["items"]]
        self.assertEqual(
            checks,
            [
                {"github": "label", "repo": "o/r", "number": 1, "label": "bug"},
                {"github": "milestone_closed", "repo": "o/r", "number": 2},
                {"registry": "HKLM\\A", "value": "B"},
                {"feature": "Demo"},
            ],
        )

    def test_incomplete_or_combined_options_are_refused(self):
        for arguments in (
            ("--check-registry-key", "HKLM\\A"),
            ("--check-registry-data", "1"),
            ("--check-feature", "a'b"),
            ("--check-feature", "Demo", "--check-milestone-closed", "o/r#2"),
            ("--check-label", "o/r#1", " "),
        ):
            with self.subTest(arguments=arguments):
                self.assertEqual(self.run_main(*arguments), 1)


if __name__ == "__main__":
    unittest.main()
