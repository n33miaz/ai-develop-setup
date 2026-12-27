"""Daily inbox notification, on temporary folders and with a fake sender: nothing is ever displayed."""

import contextlib
import datetime
import io
import json
import os
import re
import subprocess
import sys
import types
import unittest
from unittest import mock

import inbox
from inbox_testkit import InboxCase

MORNING = datetime.datetime(2030, 1, 31, 9, 0)
HOSTILE = "a'; exit 7 #\" $(1+1) `n $env:TEMP </text><b>&amp; caf\u00e9 \U0001f600"


class NotifyCase(InboxCase):
    def setUp(self):
        super().setUp()
        self.sent = []
        self.failure = None
        self.real_send = inbox.send_toast
        for name, value in (("send_toast", self.fake_send), ("toast_supported", lambda: True)):
            patcher = mock.patch.object(inbox, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.record = self.config["paths"]["notified"]

    def fake_send(self, title, body, timeout):
        if self.failure:
            raise self.failure
        self.sent.append((title, body))

    def notify(self, now=MORNING, **settings):
        return inbox.notify(dict(self.config, notify=dict(self.config["notify"], **settings)), lambda: now)[0]

    def command(self, *extra, **settings):
        text = inbox.CONFIG.read_text(encoding="utf-8")
        for key, value in {"earliest_hour": 0, **settings}.items():
            text, count = re.subn(r"(?m)^%s = .*$" % key, "%s = %s" % (key, value), text)
            self.assertEqual(count, 1)
        config = self.folder / "custom.toml"
        config.write_text(text, encoding="utf-8")
        argv = [part for key, path in self.paths.items() for part in ("--" + key, str(path))]
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = inbox.main(argv + ["--config", str(config), *extra, "notify"])
        return code, out.getvalue(), err.getvalue()

    def assert_failed(self, result):
        code, out, err = result
        self.assertEqual((code, out), (1, ""))
        self.assertEqual(len(err.splitlines()), 1, err)
        self.assertTrue(err.startswith("inbox: notification not sent: "), err)
        self.assertEqual(self.sent, [])
        self.assertFalse(self.record.exists() and self.record.read_bytes())


class Selection(NotifyCase):
    def test_urgent_is_the_default_and_ignores_other_items(self):
        self.add("plain")
        self.assertIn("no open item", self.notify())
        self.assertEqual(self.sent, [])
        self.assertFalse(self.record.exists())
        self.add("approve", priority="urgent")
        self.assertEqual(self.notify(), "sent")
        self.assertEqual(self.sent, [("Owner tasks: 1 urgent, 2 open", "#2 approve")])

    def test_off_sends_nothing(self):
        self.add("approve", priority="urgent")
        self.assertIn("off", self.notify(toast="off"))
        self.assertEqual(self.sent, [])
        self.assertFalse(self.record.exists())

    def test_all_covers_every_priority_up_to_the_item_limit(self):
        for text in ("one", "two", "three"):
            self.add(text)
        self.assertEqual(self.notify(toast="all", max_items=2), "sent")
        self.assertEqual(self.sent, [("Owner tasks: 0 urgent, 3 open", "#1 one\n#2 two")])

    def test_urgent_items_are_picked_wherever_they_sort(self):
        # A repeated name takes the last rank, so urgent items no longer sort first.
        self.config["items"] = dict(self.config["items"], priorities=["urgent", "high", "urgent"])
        self.add("later", priority="high")
        self.add("approve", priority="urgent")
        self.assertEqual(self.notify(), "sent")
        self.assertEqual(self.sent, [("Owner tasks: 1 urgent, 2 open", "#2 approve")])

    def test_owner_edits_not_yet_imported_count(self):
        self.add("ticked", priority="urgent")
        self.edit("- [ ]", "- [x]")
        self.assertIn("no open item", self.notify())


class OncePerDay(NotifyCase):
    def setUp(self):
        super().setUp()
        self.add("approve", priority="urgent")

    def test_waits_for_the_earliest_hour(self):
        self.assertIn("before 9:00", self.notify(MORNING.replace(hour=8, minute=59)))
        self.assertEqual(self.sent, [])
        self.assertEqual(self.notify(MORNING), "sent")

    def test_second_run_waits_for_the_next_day(self):
        self.assertEqual(self.notify(), "sent")
        self.assertIn("already notified", self.notify(MORNING.replace(hour=23)))
        self.assertEqual(len(self.sent), 1)
        self.assertEqual(self.notify(MORNING + datetime.timedelta(days=1)), "sent")
        self.assertEqual(len(self.sent), 2)

    def clock_reading(self, *moments):
        """Make the command read `moments` in order, then keep reading the last one."""
        pending = list(moments)

        class Clock(datetime.datetime):
            @classmethod
            def now(cls, tz=None):
                return pending.pop(0) if len(pending) > 1 else pending[0]

        fake = types.SimpleNamespace(datetime=Clock, date=datetime.date)
        return mock.patch.object(inbox, "datetime", fake)

    def test_records_the_day_of_the_send_not_of_the_start(self):
        late, after = datetime.datetime(2030, 1, 31, 23, 59), datetime.datetime(2030, 2, 1, 0, 1)
        with self.clock_reading(late, late, after):
            self.assertEqual(self.command()[1], "notify: sent\n")
        self.assertEqual(self.record.read_text(encoding="utf-8"), "2030-02-01\n")

    def test_run_that_crossed_midnight_sees_the_new_record(self):
        self.record.write_text("2030-02-01\n", encoding="utf-8")
        with self.clock_reading(datetime.datetime(2030, 1, 31, 23, 59), datetime.datetime(2030, 2, 1, 0, 1)):
            self.assertIn("already notified", self.command()[1])
        self.assertEqual(self.sent, [])

    def test_store_and_rendered_file_are_not_changed(self):
        self.write(self.markdown() + "!urgent typed by hand\n")
        before = [self.paths[key].read_bytes() for key in ("store", "markdown")]
        self.assertEqual(self.notify(), "sent")
        self.assertEqual([self.paths[key].read_bytes() for key in ("store", "markdown")], before)
        self.assertEqual(self.record.read_text(encoding="utf-8"), "2030-01-31\n")

    def test_failed_sender_leaves_the_day_unused(self):
        self.failure = inbox.InboxError("sender\nfailed")
        self.assert_failed(self.command())
        self.failure = None
        code, out, err = self.command()
        self.assertEqual((code, out, err), (0, "notify: sent\n", ""))
        self.assertIn("already notified", self.command()[1])
        self.assertEqual(len(self.sent), 1)

    def test_nothing_is_sent_when_the_day_cannot_be_recorded(self):
        with mock.patch.object(inbox, "write_atomic", side_effect=PermissionError("read-only")):
            self.assert_failed(self.command())

    def test_record_failure_after_the_send_is_not_reported_as_unsent(self):
        real_write, calls = inbox.write_atomic, []

        def write(*args):
            calls.append(args)
            if len(calls) > 1:
                raise PermissionError("held by a scanner")
            return real_write(*args)

        with mock.patch.object(inbox, "write_atomic", write):
            code, out, err = self.command()
        self.assertEqual((code, out, len(self.sent), len(err.splitlines())), (1, "", 1, 1), err)
        self.assertTrue(err.startswith("inbox: notification sent, but the day was not recorded"), err)
        self.assertIn("held by a scanner", err)

    def test_record_failure_before_the_send_names_the_record(self):
        with mock.patch.object(inbox, "write_atomic", side_effect=PermissionError("read-only")):
            result = self.command()
        self.assert_failed(result)
        self.assertIn("cannot write the record", result[2])

    def test_concurrent_run_does_not_send_and_writers_are_not_blocked(self):
        outcomes = []

        def send(*args):
            self.sent.append(args)
            no_wait = dict(self.config, sync=dict(self.config["sync"], lock_timeout_seconds=0))
            with self.assertRaises(inbox.InboxError):
                inbox.notify(no_wait, lambda: MORNING)
            outcomes.append(inbox.add(no_wait, "added meanwhile")[0])

        with mock.patch.object(inbox, "send_toast", send):
            self.notify()
        self.assertEqual((len(self.sent), outcomes), (1, [2]))


class Failures(NotifyCase):
    def test_missing_inbox_fails_and_creates_nothing(self):
        self.assert_failed(self.command())
        self.assertEqual([p.name for p in self.folder.iterdir()], ["custom.toml"])

    def test_corrupt_inbox_fails_and_is_kept(self):
        self.add("approve", priority="urgent")
        for bad in (b"{broken", b"\xff\xfe\x00", b"[" * 200000):
            self.paths["store"].write_bytes(bad)
            self.assert_failed(self.command())
            self.assertEqual(self.paths["store"].read_bytes(), bad)

    def test_invalid_settings_are_refused(self):
        self.add("approve", priority="urgent")
        cases = [("toast", '"never"'), ("toast", "false"), ("toast", "[]"), ("earliest_hour", 24), ("earliest_hour", -1)]
        cases += [("max_items", 0), ("max_items", 5), ("max_text_chars", 19), ("max_text_chars", 161)]
        cases += [("timeout_seconds", 0), ("timeout_seconds", "true")]
        for key, value in cases:
            with self.subTest(key=key, value=value):
                self.assert_failed(self.command(**{key: value}))

    def test_config_without_the_section_uses_the_defaults(self):
        text = inbox.CONFIG.read_text(encoding="utf-8")
        path = self.folder / "old.toml"
        path.write_text(re.sub(r"(?s)\[notify\].*?(?=\n\[)", "", text), encoding="utf-8")
        self.assertNotIn("notify", path.read_text(encoding="utf-8"))
        self.assertEqual(inbox.load_config(path, overrides=self.paths)["notify"], self.config["notify"])

    def test_other_platforms_do_nothing_and_say_so(self):
        self.add("approve", priority="urgent")
        with mock.patch.object(inbox, "toast_supported", return_value=False):
            code, out, err = self.command()
        self.assertEqual((code, err, self.sent), (0, "", []))
        self.assertIn("only available on Windows", out)
        self.assertFalse(self.record.exists())


class Sender(NotifyCase):
    def send(self, run, title="title", body="body"):
        with mock.patch.object(inbox.subprocess, "run", run):
            self.real_send(title, body, 30)

    def test_hostile_text_is_cleaned_and_capped(self):
        store = {"version": 1, "revision": 0, "next_id": 2, "items": []}
        text = "a\nb\x1b[2J\x00\u202e\ud800\uffff " + "z" * 500
        store["items"].append({"id": 1, "text": text, "priority": "urgent", "due": None, "state": "open"})
        self.paths["store"].parent.mkdir(parents=True)
        self.paths["store"].write_text(json.dumps(store), encoding="utf-8")
        self.assertEqual(self.notify(max_text_chars=40), "sent")
        body = self.sent[0][1]
        self.assertEqual(body, "#1 a b [2J " + "z" * 26 + "...")
        self.assertEqual(len(body), 40)

    def test_text_travels_only_as_data_to_a_windowless_process(self):
        run = mock.Mock(return_value=subprocess.CompletedProcess([], 0, b"", b""))
        with mock.patch.dict(os.environ, {"EXAMPLE_API_KEY": "x", "PSMODULEPATH": "x"}):
            self.send(run, body=HOSTILE)
        argv, options = run.call_args.args[0], run.call_args.kwargs
        self.assertTrue(argv[0].endswith("powershell.exe"))
        self.assertEqual(argv[-1], inbox.TOAST_SCRIPT)
        self.assertNotIn("exit 7", " ".join(argv))
        self.assertEqual(json.loads(options["input"]), {"title": "title", "body": HOSTILE})
        self.assertEqual(options["creationflags"], 0x08000000)
        self.assertEqual(options["timeout"], 30)
        self.assertLessEqual(set(options["env"]), set(inbox.TOAST_ENV))

    def test_every_sender_failure_is_an_inbox_error(self):
        failures = (
            mock.Mock(return_value=subprocess.CompletedProcess([], 1, b"", b"\xff" * 1000)),
            mock.Mock(side_effect=subprocess.TimeoutExpired("x", 30)),
            mock.Mock(side_effect=FileNotFoundError("powershell.exe")),
        )
        for run in failures:
            with self.assertRaises(inbox.InboxError) as caught:
                self.send(run)
            self.assertLess(len(str(caught.exception)), 300)

    @unittest.skipUnless(sys.platform == "win32", "needs Windows PowerShell")
    def test_notifications_turned_off_in_windows_leave_the_day_unused(self):
        # Fakes the setting; the notifier is never created and nothing can be displayed.
        start = inbox.TOAST_SCRIPT.index("    $notifier = ")
        end = inbox.TOAST_SCRIPT.index("    if ($setting -ne ")
        script = inbox.TOAST_SCRIPT[:start] + "    $setting = 'DisabledForUser'\n" + inbox.TOAST_SCRIPT[end:]
        script = script.replace(inbox.TOAST_SHOW, "")
        self.assertNotIn(".Show(", script)
        real_run = subprocess.run

        def run(argv, **options):
            return real_run(argv[:-1] + [script], **options)

        self.add("approve", priority="urgent")
        with mock.patch.object(inbox, "send_toast", self.real_send), mock.patch.object(inbox.subprocess, "run", run):
            result = self.command()
        self.assert_failed(result)
        self.assertIn("notifications are off in Windows: DisabledForUser", result[2])

    @unittest.skipUnless(sys.platform == "win32", "needs Windows PowerShell")
    def test_real_script_keeps_hostile_text_as_text(self):
        # Prints the notification as character codes in place of the only call that displays it.
        dump = "[Console]::Out.Write(($xml.GetXml().ToCharArray() | ForEach-Object { [int]$_ }) -join ' '); return"
        anchor = "    $app = "
        script = inbox.TOAST_SCRIPT.replace(inbox.TOAST_SHOW, "").replace(anchor, "    %s\n%s" % (dump, anchor))
        self.assertNotIn(".Show(", script)
        real_run, results = subprocess.run, []

        def run(argv, **options):
            results.append(real_run(argv[:-1] + [script], **options))
            return results[0]

        self.send(run, title="T'1", body=HOSTILE)
        units = [int(code) for code in results[0].stdout.split()]
        xml = b"".join(unit.to_bytes(2, "little") for unit in units).decode("utf-16-le")
        escaped = HOSTILE.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
        self.assertIn("<text>T'1</text><text>%s</text>" % escaped, xml)


if __name__ == "__main__":
    unittest.main()
