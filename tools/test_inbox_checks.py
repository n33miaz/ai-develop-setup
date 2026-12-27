"""Checks that close items, and the paths they must never read."""

import contextlib
import io
import json
import threading
import unittest
from unittest import mock

import inbox
from inbox_testkit import ROOT, InboxCase


class Checks(InboxCase):
    def test_path_and_pattern_checks_close_items(self):
        target = self.folder / "flag.txt"
        self.add("create it", check_path=str(target))
        self.add("enable it", check_path=str(target), pattern="^enabled = true$")
        self.add("no check")
        self.assertEqual(inbox.run_checks(self.config)[0], [])
        target.write_text("enabled = false\n", encoding="utf-8")
        self.assertEqual(inbox.run_checks(self.config)[0], [1])
        target.write_text("x\nenabled = true\n", encoding="utf-8")
        self.assertEqual(inbox.run_checks(self.config)[0], [2])
        self.assertEqual(self.states(), {"create it": "done", "enable it": "done", "no check": "open"})

    def test_checks_run_outside_the_lock(self):
        self.add("slow", check_path=str(self.folder))
        self.config["sync"]["lock_timeout_seconds"] = 0.2
        real = inbox.passes

        def add_while_checking(check, config):
            self.add("added during check")
            return real(check, config)

        with mock.patch.object(inbox, "passes", add_while_checking):
            self.assertEqual(inbox.run_checks(self.config)[0], [1])
        self.assertEqual(self.states(), {"slow": "done", "added during check": "open"})

    def test_a_slow_check_does_not_block_other_writers(self):
        self.add("slow", check_path=str(self.folder))
        self.config["sync"]["lock_timeout_seconds"] = 0.2
        started, release, closed = threading.Event(), threading.Event(), []

        def slow(check, config):
            started.set()
            release.wait(30)
            return True

        with mock.patch.object(inbox, "passes", slow):
            checking = threading.Thread(target=lambda: closed.extend(inbox.run_checks(self.config)[0]))
            checking.start()
            try:
                self.assertTrue(started.wait(30))
                self.add("written meanwhile")
                self.assertTrue(checking.is_alive())
            finally:
                release.set()
                checking.join(30)
        self.assertEqual(closed, [1])
        self.assertEqual(self.states(), {"slow": "done", "written meanwhile": "open"})

    def test_credential_like_files_are_never_read(self):
        secret = self.folder / "credentials.json"
        secret.write_text("value", encoding="utf-8")
        with self.assertRaises(inbox.InboxError):
            self.add("probe", check_path=str(secret), pattern="value")
        with mock.patch("builtins.open", side_effect=AssertionError("opened")):
            self.assertFalse(inbox.passes({"path": str(secret), "pattern": "value"}, self.config))

    def test_protected_paths_are_not_probed_even_without_a_pattern(self):
        secret = self.folder / "auth.json"
        secret.write_text("x", encoding="utf-8")
        with self.assertRaises(inbox.InboxError):
            self.add("probe", check_path=str(secret))
        with mock.patch.object(inbox.os.path, "exists", side_effect=AssertionError("probed")):
            self.assertFalse(inbox.passes({"path": str(secret)}, self.config))

    def test_content_read_limit_must_be_positive(self):
        for value in (-1, 0, "1", True):
            config = self.folder / "bad.toml"
            text = (ROOT / "defaults" / "inbox.toml").read_text(encoding="utf-8")
            literal = "true" if value is True else json.dumps(value)
            config.write_text(text.replace("max_file_bytes = 1048576", "max_file_bytes = %s" % literal), encoding="utf-8")
            with self.subTest(value=value), self.assertRaises(inbox.InboxError):
                inbox.load_config(config, self.paths)

    def test_usage_errors_exit_two(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as raised:
            inbox.main(["nope"])
        self.assertEqual(raised.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
