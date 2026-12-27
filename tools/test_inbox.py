"""Inbox commands and the owner's edits to the file, on temporary folders only."""

import json
import subprocess
import sys
import unittest
from unittest import mock

import inbox
from inbox_testkit import ROOT, InboxCase


class Commands(InboxCase):
    def test_add_renders_by_priority_and_due(self):
        self.add("later", priority="low")
        self.add("plain")
        self.add("now", priority="urgent", due="2030-01-02")
        lines = self.markdown().splitlines()
        self.assertEqual(lines[0], "# Owner tasks <!-- inbox-rev:3 -->")
        self.assertEqual(
            lines[2:],
            [
                "- [ ] !urgent now due:2030-01-02 <!-- inbox:3 -->",
                "- [ ] !normal plain <!-- inbox:2 -->",
                "- [ ] !low later <!-- inbox:1 -->",
            ],
        )

    def test_done_and_drop_leave_the_file(self):
        first, second = self.add("first"), self.add("second")
        inbox.finish(self.config, first, "done")
        inbox.finish(self.config, second, "dropped")
        self.assertEqual(self.states(), {"first": "done", "second": "dropped"})
        self.assertNotIn("- [", self.markdown())
        with self.assertRaises(inbox.InboxError):
            inbox.finish(self.config, first, "done")

    def test_add_refuses_text_that_would_not_survive_the_file(self):
        for text in ("two\nlines", "", "x <!-- y", "pay due:2030-01-01"):
            with self.subTest(text=text), self.assertRaises(inbox.InboxError):
                self.add(text)
        with self.assertRaises(inbox.InboxError):
            self.add("x", priority="nope")
        with self.assertRaises(inbox.InboxError):
            self.add("x", due="2030-13-01")
        self.assertFalse(self.paths["store"].exists())

    def test_render_without_changes_does_not_rewrite(self):
        self.add("stable")
        with mock.patch.object(inbox.os, "replace", side_effect=AssertionError("rewrote")):
            inbox.sync(self.config)

    def test_command_line(self):
        base = [sys.executable, str(ROOT / "tools" / "inbox.py")]
        for name, path in self.paths.items():
            base += ["--" + name, str(path)]

        def run(*args):
            return subprocess.run(base + list(args), capture_output=True, text=True)

        self.assertEqual(run("add", "from shell", "--priority", "high").stdout, "added 1\n")
        self.assertEqual(run("list").stdout, "1 open !high from shell\n")
        self.assertEqual(run("done", "1").returncode, 0)
        self.assertEqual(json.loads(run("list", "--all", "--json").stdout)[0]["state"], "done")
        failed = run("drop", "7")
        self.assertEqual((failed.returncode, "no open item" in failed.stderr), (1, True))

    def test_list_does_not_write_the_store_or_the_markdown(self):
        self.add("item")
        base = [sys.executable, str(ROOT / "tools" / "inbox.py")]
        for name, path in self.paths.items():
            base += ["--" + name, str(path)]
        store_before = self.paths["store"].read_bytes()
        markdown_before = self.paths["markdown"].read_bytes()
        result = subprocess.run(base + ["list"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(self.paths["store"].read_bytes(), store_before)
        self.assertEqual(self.paths["markdown"].read_bytes(), markdown_before)


class OwnerEdits(InboxCase):
    def test_tick_closes_the_item(self):
        self.add("sign in")
        self.edit("- [ ] !normal sign in", "- [x] !normal sign in")
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"sign in": "done"})
        self.assertNotIn("sign in", self.markdown())

    def test_deleted_line_drops_the_item(self):
        self.add("keep")
        self.add("remove me")
        self.delete_lines("remove me")
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"keep": "open", "remove me": "dropped"})

    def test_non_bullet_hand_written_line_becomes_an_item(self):
        self.write("# Owner tasks <!-- inbox-rev:1 -->\n\n=== underline ===\n- [ ] item\n")
        inbox.sync(self.config)
        self.assertIn("=== underline ===", self.states())
        self.assertIn("item", self.states())

    def test_hand_written_lines_are_imported_once(self):
        self.add("existing")
        self.write(self.markdown() + "buy a cable\n* [ ] !urgent plug it in due:2030-05-01\n- [x] already did\n")
        inbox.sync(self.config)
        inbox.sync(self.config)
        self.assertEqual(
            self.states(),
            {"existing": "open", "buy a cable": "open", "plug it in": "open", "already did": "done"},
        )
        self.assertEqual(self.markdown().count("buy a cable"), 1)
        self.assertIn("- [ ] !urgent plug it in due:2030-05-01 <!-- inbox:", self.markdown())

    def test_edited_line_updates_the_item(self):
        self.add("old words")
        self.edit("!normal old words", "!high new words due:2031-01-01")
        items = inbox.snapshot(self.config)[0]["items"]
        self.assertEqual(
            [(i["id"], i["text"], i["priority"], i["due"]) for i in items],
            [(1, "new words", "high", "2031-01-01")],
        )

    def test_command_keeps_pending_owner_edits(self):
        self.add("first")
        self.edit("- [ ]", "- [x]")
        self.write(self.markdown() + "typed by hand\n")
        self.add("second")
        self.assertEqual(self.states(), {"first": "done", "typed by hand": "open", "second": "open"})

    def test_many_missing_lines_close_nothing(self):
        names = ["a1", "b2", "c3", "d4"]
        for name in names:
            self.add(name)
        self.delete_lines(*names)
        _, warnings = inbox.sync(self.config)
        self.assertIn("nothing was dropped", warnings[0])
        self.assertEqual(set(self.states().values()), {"open"})
        for name in names:
            self.assertIn(name, self.markdown())

    def test_removal_limit_is_a_parameter(self):
        self.add("a1")
        self.config["sync"]["max_removed_lines"] = 0
        self.delete_lines("a1")
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"a1": "open"})

    def test_missing_empty_or_headerless_file_closes_nothing(self):
        self.add("survivor")
        for damage in (self.paths["markdown"].unlink, lambda: self.write(""), lambda: self.write("note\n")):
            damage()
            inbox.sync(self.config)
            self.assertEqual(self.states()["survivor"], "open")
            self.assertIn("survivor", self.markdown())

    def test_header_without_its_revision_is_not_imported_as_an_item(self):
        self.add("survivor")
        self.edit(" <!-- inbox-rev:1 -->", "")
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"survivor": "open"})

    def test_stale_copy_does_not_drop_newer_items_or_reopen(self):
        first = self.add("first")
        stale = self.markdown()
        self.add("second")
        inbox.finish(self.config, first, "done")
        self.write(stale)
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"first": "done", "second": "open"})

    def test_undoing_an_owner_tick_reopens(self):
        self.add("oops")
        before = self.markdown()
        self.edit("- [ ]", "- [x]")
        inbox.sync(self.config)
        self.write(before)
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"oops": "open"})

    def test_lost_store_is_rebuilt_without_merging_lines(self):
        for name in ("one", "two"):
            self.add(name)
        self.delete_lines("one")
        self.write(self.markdown() + "- [ ] copy <!-- inbox:2 -->\n- [ ] other <!-- inbox:1 -->\n")
        self.paths["store"].unlink()
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"two": "open", "copy": "open", "other": "open"})

    def test_bom_and_crlf_from_an_editor_are_accepted(self):
        self.add("windows")
        text = self.markdown().replace("- [ ]", "- [x]").replace("\n", "\r\n")
        self.paths["markdown"].write_bytes(b"\xef\xbb\xbf" + text.encode("utf-8"))
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"windows": "done"})


if __name__ == "__main__":
    unittest.main()
