"""The short read-only handoff block."""

import contextlib
import datetime
import io
import json
import re
import subprocess
import sys
import unittest
from unittest import mock

import inbox
from inbox_testkit import ROOT, InboxCase


class Handoff(InboxCase):
    def day(self, offset):
        return (datetime.date.today() + datetime.timedelta(days=offset)).isoformat()

    def handoff(self, *extra):
        argv = [part for key, path in self.paths.items() for part in ("--" + key, str(path))]
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = inbox.main(argv + list(extra) + ["handoff"])
        return code, out.getvalue(), err.getvalue()

    def custom_config(self, **values):
        text = inbox.CONFIG.read_text(encoding="utf-8")
        for key, value in values.items():
            text, count = re.subn(r"(?m)^%s = .*$" % key, "%s = %s" % (key, value), text)
            self.assertEqual(count, 1)
        path = self.folder / "custom.toml"
        path.write_text(text, encoding="utf-8")
        return "--config", str(path)

    def files(self):
        return {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in self.folder.rglob("*") if p.is_file()}

    def assert_unavailable(self, result):
        code, out, err = result
        self.assertEqual((code, out), (0, ""))
        self.assertEqual(len(err.splitlines()), 1, err)
        self.assertTrue(err.startswith("inbox: handoff block unavailable: "), err)

    def test_counts_then_urgent_overdue_and_due_soon(self):
        self.add("soon", due=self.day(3))
        self.add("today", priority="low", due=self.day(0))
        self.add("too far", priority="high", due=self.day(4))
        self.add("late", priority="low", due=self.day(-1))
        self.add("no date")
        self.add("now", priority="urgent")
        self.add("now and late", priority="urgent", due=self.day(-2))
        inbox.finish(self.config, self.add("closed", priority="urgent"), "done")
        code, out, err = self.handoff()
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(
            out.splitlines(),
            [
                "Owner inbox: 7 open, 2 overdue, 2 due soon; urgent 2, high 1, normal 2, low 2",
                "- #7 urgent, overdue %s: now and late" % self.day(-2),
                "- #6 urgent: now",
                "- #4 low, overdue %s: late" % self.day(-1),
                "- #1 normal, due %s: soon" % self.day(3),
                "- #2 low, due %s: today" % self.day(0),
            ],
        )

    def test_empty_inbox_is_not_reported_as_unavailable(self):
        inbox.finish(self.config, self.add("only"), "done")
        self.assertEqual(self.handoff(), (0, "Owner inbox: 0 open, 0 overdue, 0 due soon\n", ""))

    def test_line_limit_is_a_parameter_and_omissions_are_stated(self):
        for index in range(7):
            self.add("item %d" % index, priority="urgent")
        lines = self.handoff()[1].splitlines()
        self.assertEqual(len(lines), 8)
        self.assertNotIn("listing", lines[0])
        self.add("item 7", priority="urgent")
        lines = self.handoff()[1].splitlines()
        self.assertEqual(len(lines), 8)
        self.assertIn("listing 7 of 8", lines[0])
        for limit in (1, 3):
            lines = self.handoff(*self.custom_config(max_lines=limit))[1].splitlines()
            self.assertEqual(len(lines), limit)
            self.assertIn("listing %d of 8" % (limit - 1), lines[0])

    def test_block_cannot_be_configured_past_eight_lines(self):
        for index in range(12):
            self.add("item %d" % index, priority="urgent")
        self.assert_unavailable(self.handoff(*self.custom_config(max_lines=9)))
        self.assertEqual(len(self.handoff(*self.custom_config(max_lines=8))[1].splitlines()), 8)

    def test_due_soon_window_is_a_parameter(self):
        self.add("today", due=self.day(0))
        self.add("tomorrow", due=self.day(1))
        out = self.handoff(*self.custom_config(due_soon_days=0))[1]
        self.assertIn(": today", out)
        self.assertNotIn(": tomorrow", out)
        self.assertIn(": tomorrow", self.handoff(*self.custom_config(due_soon_days=1000000))[1])

    def test_item_text_cannot_add_lines_or_control_the_terminal(self):
        self.add("x", priority="urgent")
        store = json.loads(self.paths["store"].read_text(encoding="utf-8"))
        self.paths["markdown"].unlink()
        store["items"][0]["text"] = "a\nb\r\x1b[2Jc\x85d\u2028e\u202ef\u200bg\ud800h\x00 " + "z" * 500
        self.paths["store"].write_text(json.dumps(store), encoding="utf-8")
        out = self.handoff()[1]
        self.assertEqual(len(out.splitlines()), 2)
        line = out.splitlines()[1]
        self.assertTrue(line.startswith("- #1 urgent: a b [2Jc d efgh zzz"), ascii(line))
        self.assertTrue(line.endswith("z..."))
        self.assertEqual(len(line), 160)
        self.assertEqual(len(self.handoff(*self.custom_config(max_line_chars=40))[1].splitlines()[1]), 40)

    def test_reads_owner_edits_without_writing_anything(self):
        self.add("ticked", priority="urgent")
        self.edit("- [ ]", "- [x]")
        self.write(self.markdown() + "!urgent typed by hand\n")
        before = self.files()
        out = self.handoff()[1]
        self.assertIn("typed by hand", out)
        self.assertNotIn("ticked", out)
        self.assertEqual(self.files(), before)

    def test_lock_covers_only_the_reads(self):
        self.add("item", priority="urgent")
        original = inbox.import_edits

        def probe(*args):
            with inbox.locked(dict(self.config, sync=dict(self.config["sync"], lock_timeout_seconds=0))):
                return original(*args)

        with mock.patch.object(inbox, "import_edits", probe):
            code, out, err = self.handoff()
        self.assertEqual((code, err), (0, ""))
        self.assertIn(": item", out)

    def test_missing_inbox_prints_nothing_and_creates_nothing(self):
        self.assert_unavailable(self.handoff())
        self.assertEqual(list(self.folder.iterdir()), [])

    def test_corrupt_unreadable_or_locked_inbox_never_fails(self):
        self.add("item", priority="urgent")
        good = self.paths["store"].read_bytes()
        for bad in (b"", b"{broken", b"\xff\xfe\x00", b"[]", b"[" * 200000):
            self.paths["store"].write_bytes(bad)
            self.assert_unavailable(self.handoff())
            self.assertEqual(self.paths["store"].read_bytes(), bad)
        self.paths["store"].write_bytes(good)
        with inbox.locked(self.config):
            self.assert_unavailable(self.handoff(*self.custom_config(lock_timeout_seconds=0)))
        self.paths["markdown"].unlink()
        self.paths["markdown"].mkdir()
        self.assert_unavailable(self.handoff())

    def test_bad_config_never_fails_the_handoff(self):
        self.add("item")
        self.assert_unavailable(self.handoff("--config", str(self.folder / "absent.toml")))
        broken = self.folder / "broken.toml"
        for content in (b"[[[", b"\xff", b'handoff = "x"'):
            broken.write_bytes(content)
            self.assert_unavailable(self.handoff("--config", str(broken)))
        for bad in ({"max_lines": 0}, {"max_lines": "true"}, {"max_line_chars": 19}, {"due_soon_days": -1}):
            self.assert_unavailable(self.handoff(*self.custom_config(**bad)))

    def test_config_without_the_section_uses_the_defaults(self):
        text = inbox.CONFIG.read_text(encoding="utf-8")
        path = self.folder / "old.toml"
        path.write_text(re.sub(r"(?s)\[handoff\].*?(?=\n\[)", "", text), encoding="utf-8")
        self.assertNotIn("handoff", path.read_text(encoding="utf-8"))
        config = inbox.load_config(path, overrides=self.paths)
        self.assertEqual(config["handoff"], self.config["handoff"])

    def test_command_line_process(self):
        argv = [sys.executable, str(ROOT / "tools" / "inbox.py")]
        for key, path in self.paths.items():
            argv += ["--" + key, str(path)]
        result = subprocess.run(argv + ["handoff"], capture_output=True, text=True)
        self.assert_unavailable((result.returncode, result.stdout, result.stderr))


if __name__ == "__main__":
    unittest.main()
