"""The counts file the dashboard reads: what it holds, when it is written and when it goes away."""

import contextlib
import datetime
import io
import json
import re
from unittest import mock

import inbox
from inbox_testkit import ROOT, InboxCase

NOW = datetime.datetime(2030, 1, 10, 1, 30, tzinfo=datetime.timezone(datetime.timedelta(hours=3)))


class Counts(InboxCase):
    def setUp(self):
        super().setUp()
        self.counts_file = self.config["paths"]["counts"]

    def run_main(self, *args):
        base = [part for name, path in self.paths.items() for part in ("--" + name, str(path))]
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = inbox.main(base + list(args))
        return code, err.getvalue()

    def record(self):
        return json.loads(self.counts_file.read_text(encoding="utf-8"))

    def item(self, created, priority="normal", due=None, state="open"):
        return {"text": "Renew the certificate", "priority": priority, "due": due, "created": created, "state": state}

    def test_counts_by_urgency_and_age(self):
        items = [
            self.item("2030-01-10", "urgent", "2030-01-09"),
            self.item("2030-01-11", "high", "2030-01-10"),
            self.item("2030-01-09", due="2030-01-13"),
            self.item("2030-01-03", "waiting", "2030-01-14"),
            self.item("2030-01-02", "retired"),
            self.item(None, "low", "someday"),
            self.item("not a date", "low"),
            self.item("2030-01-10", "urgent", "2030-01-01", state="done"),
        ]
        for ident, item in enumerate(items, 1):
            item["id"] = ident
        counts = inbox.inbox_counts({"items": items}, self.config, NOW)
        self.assertEqual(
            counts,
            {
                "version": 1,
                # The day is the local one; the instant is in UTC.
                "counted_at": "2030-01-09T22:30:00Z",
                "open": 7,
                "by_priority": [
                    {"priority": "urgent", "count": 1},
                    {"priority": "high", "count": 1},
                    {"priority": "normal", "count": 1},
                    {"priority": "low", "count": 2},
                    {"priority": "waiting", "count": 1},
                ],
                "other_priority": 1,
                "overdue": 1,
                "due_soon": 2,
                "due_soon_days": 3,
                "by_age": {"today": 2, "recent": 2, "older": 1, "undated": 2},
                "recent_days": 7,
            },
        )

    def test_due_soon_window_stops_at_the_contract_maximum(self):
        schema = ROOT / "contracts" / "schemas" / "record.inbox-counts.v1.schema.json"
        limit = json.loads(schema.read_text(encoding="utf-8"))["properties"]["due_soon_days"]["maximum"]
        text = inbox.CONFIG.read_text(encoding="utf-8")
        path = self.folder / "window.toml"
        for days in (limit, limit + 1):
            changed, count = re.subn(r"(?m)^due_soon_days = .*$", "due_soon_days = %d" % days, text)
            self.assertEqual(count, 1)
            path.write_text(changed, encoding="utf-8")
            with self.subTest(days=days):
                if days == limit:
                    config = inbox.load_config(path, overrides=self.paths)
                    self.assertEqual(inbox.inbox_counts({"items": []}, config, NOW)["due_soon_days"], limit)
                else:
                    with self.assertRaisesRegex(inbox.InboxError, "due_soon_days must be at most %d" % limit):
                        inbox.load_config(path, overrides=self.paths)

    def test_the_file_has_the_contract_fields_and_no_item_text(self):
        self.assertEqual(self.run_main("add", "Renew the certificate", "--priority", "urgent")[0], 0)
        golden = ROOT / "contracts" / "golden" / "record.inbox-counts.v1" / "valid" / "01-base.json"
        expected = json.loads(golden.read_text(encoding="utf-8"))
        self.assertEqual(list(self.record()), list(expected))
        self.assertEqual(list(self.record()["by_age"]), list(expected["by_age"]))
        self.assertNotIn("certificate", self.counts_file.read_text(encoding="utf-8"))

    def test_commands_and_owner_edits_refresh_the_file(self):
        self.run_main("add", "first")
        self.run_main("add", "second")
        self.assertEqual(self.record()["open"], 2)
        self.run_main("done", "1")
        self.assertEqual(self.record()["open"], 1)
        self.edit("- [ ] !normal second", "- [x] !normal second")
        self.run_main("list")
        self.assertEqual(self.record()["open"], 1)
        self.run_main("check")
        self.assertEqual(self.record()["open"], 0)

    def test_the_scheduled_run_refreshes_the_file(self):
        self.add("first")
        self.assertFalse(self.counts_file.exists())
        with mock.patch.object(inbox, "toast_supported", return_value=False):
            self.assertEqual(self.run_main("scheduled")[0], 0)
        self.assertEqual(self.record()["open"], 1)

    def test_an_unreadable_inbox_leaves_no_counts(self):
        self.run_main("add", "first")
        self.paths["store"].write_text("{broken", encoding="utf-8")
        code, err = self.run_main("check")
        self.assertEqual(code, 1)
        self.assertIn("dashboard counts not updated", err)
        self.assertFalse(self.counts_file.exists())
        self.assertEqual(self.paths["store"].read_text(encoding="utf-8"), "{broken")

    def test_a_failed_write_does_not_fail_the_command(self):
        with mock.patch.object(inbox, "publish_counts", side_effect=OSError("disk full")):
            code, err = self.run_main("add", "first")
        self.assertEqual((code, self.states()), (0, {"first": "open"}))
        self.assertIn("disk full", err)

    def test_a_priority_name_outside_the_contract_is_refused(self):
        self.config["items"]["priorities"].append("muito-é")
        self.add("first")
        with self.assertRaises(inbox.InboxError):
            inbox.publish_counts(self.config)
        self.assertFalse(self.counts_file.exists())

    def test_a_file_of_another_inbox_is_never_replaced_or_removed(self):
        self.add("first")
        other = b'{"version": 1, "next_id": 2, "items": []}'
        for broken in (False, True):
            with self.subTest(broken=broken):
                self.counts_file.write_bytes(other)
                if broken:
                    self.paths["store"].write_text("{broken", encoding="utf-8")
                with self.assertRaisesRegex(inbox.InboxError, "left untouched"):
                    inbox.publish_counts(self.config)
                self.assertEqual(self.counts_file.read_bytes(), other)

    def test_the_scheduled_run_removes_the_counts_of_a_removed_inbox(self):
        self.run_main("add", "first")
        for name in ("store", "markdown"):
            self.paths[name].unlink()
        with mock.patch.object(inbox, "toast_supported", return_value=False):
            code, err = self.run_main("scheduled")
        self.assertEqual(code, 0)
        self.assertNotIn("dashboard counts", err)
        self.assertFalse(self.counts_file.exists())

    def test_nothing_is_created_without_an_inbox(self):
        inbox.publish_counts(self.config)
        self.assertEqual(list(self.folder.iterdir()), [])
