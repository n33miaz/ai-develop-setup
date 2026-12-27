"""What keeps the inbox files intact: failures, stale copies and concurrent writers."""

import json
import subprocess
import sys
import unittest
from pathlib import Path
from unittest import mock

import inbox
from inbox_testkit import ROOT, InboxCase


class Safety(InboxCase):
    def test_unreadable_inputs_change_nothing(self):
        self.add("kept")
        for name, data in (("markdown", b"\xff\xfe-"), ("store", b"{broken")):
            original = self.paths[name].read_bytes()
            self.paths[name].write_bytes(data)
            with self.subTest(name=name), self.assertRaises(inbox.InboxError):
                inbox.sync(self.config)
            self.assertEqual(self.paths[name].read_bytes(), data)
            self.paths[name].write_bytes(original)

    def test_failed_replace_keeps_the_old_file_and_no_temp(self):
        self.add("old")
        before = self.paths["store"].read_bytes()
        with mock.patch.object(inbox.os, "replace", side_effect=OSError("disk")), self.assertRaises(OSError):
            self.add("new")
        self.assertEqual(self.paths["store"].read_bytes(), before)
        self.assertEqual(list(self.folder.rglob("*.tmp")), [])

    def test_stop_between_store_and_file_loses_and_duplicates_nothing(self):
        done = self.add("to close")
        self.write(self.markdown() + "by hand\n")
        real = inbox.write_atomic

        def stop_before_file(path, *args):
            if path == self.config["paths"]["markdown"]:
                raise OSError("stopped")
            return real(path, *args)

        def close_and_add(store):
            inbox.close_item(store, store["items"][0], "done", "command")
            inbox.new_item(store, "not yet shown", "normal", None)

        with mock.patch.object(inbox, "write_atomic", stop_before_file), self.assertRaises(OSError):
            inbox.sync(self.config, close_and_add)
        inbox.sync(self.config)
        store = json.loads(self.paths["store"].read_text(encoding="utf-8"))
        self.assertEqual(
            sorted((i["text"], i["state"]) for i in store["items"]),
            [("by hand", "open"), ("not yet shown", "open"), ("to close", "done")],
        )
        self.assertEqual(done, 1)

    def stop_markdown_write(self):
        real = inbox.write_atomic

        def stop(path, *args):
            if path == self.config["paths"]["markdown"]:
                raise OSError("stopped")
            return real(path, *args)

        return mock.patch.object(inbox, "write_atomic", stop)

    def test_headerless_import_survives_an_incomplete_write(self):
        self.write("buy a cable\n")
        with self.stop_markdown_write(), self.assertRaises(OSError):
            inbox.sync(self.config)
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"buy a cable": "open"})
        self.assertEqual(self.markdown().count("buy a cable"), 1)

    def test_store_behind_the_file_still_fences_imports(self):
        self.write("# Owner tasks <!-- inbox-rev:20 -->\n\nby hand\n")
        with self.stop_markdown_write(), self.assertRaises(OSError):
            inbox.sync(self.config)
        store = json.loads(self.paths["store"].read_text(encoding="utf-8"))
        self.assertEqual([i["hand_rev"] for i in store["items"]], [21])
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"by hand": "open"})

    def test_reopened_item_survives_an_older_file(self):
        self.add("item")
        unticked = self.markdown()
        self.edit("- [ ]", "- [x]")
        inbox.sync(self.config)
        emptied = self.markdown()
        self.write(unticked)
        inbox.sync(self.config)
        self.write(emptied)
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"item": "open"})

    def test_edit_in_the_same_save_as_a_reopen_is_kept(self):
        self.add("old text")
        unticked = self.markdown()
        self.edit("- [ ]", "- [x]")
        inbox.sync(self.config)
        self.write(unticked.replace("!normal old text", "!high new text due:2030-01-02"))
        inbox.sync(self.config)
        self.assertIn("- [ ] !high new text due:2030-01-02 <!-- inbox:1 -->", self.markdown())

    def test_owner_save_during_a_render_is_not_overwritten(self):
        self.add("base")
        real = inbox.write_atomic
        saved = []

        def owner_saves_first(path, *args):
            if path == self.config["paths"]["markdown"] and not saved:
                saved.append(True)
                self.write(self.markdown() + "typed meanwhile\n")
            return real(path, *args)

        with mock.patch.object(inbox, "write_atomic", owner_saves_first):
            self.add("added")
        self.assertEqual(self.states(), {"base": "open", "added": "open", "typed meanwhile": "open"})
        self.assertEqual(self.markdown().count("typed meanwhile"), 1)
        self.assertEqual(self.markdown().count("added"), 1)

    def test_second_writer_waits_then_gives_up(self):
        self.config["sync"]["lock_timeout_seconds"] = 0.2
        with inbox.locked(self.config):
            with self.assertRaisesRegex(inbox.InboxError, "locked"):
                inbox.sync(self.config)
        inbox.sync(self.config)

    def test_concurrent_processes_keep_every_item(self):
        base = [sys.executable, str(ROOT / "tools" / "inbox.py")]
        for name, path in self.paths.items():
            base += ["--" + name, str(path)]
        running = [subprocess.Popen(base + ["add", "item %d" % n], stdout=subprocess.DEVNULL) for n in range(8)]
        self.assertEqual([p.wait(timeout=60) for p in running], [0] * 8)
        self.assertEqual(len(self.states()), 8)

    def test_paths_must_differ(self):
        with self.assertRaises(inbox.InboxError):
            inbox.load_config(overrides=dict(self.paths, store=self.paths["markdown"]))

    def test_no_other_script_names_the_inbox_files(self):
        defaults = inbox.load_config()["paths"]
        names = [defaults["markdown"].name, defaults["store"].name, "inbox.toml"]
        own = {"tools/inbox.py", "tools/inbox_testkit.py", "tools/test_inbox_safety.py"}
        own |= {"tools/test_inbox_checks.py", "tools/test_inbox_schedule.py"}
        code = {".py", ".sh", ".ps1", ".psm1", ".cmd", ".bat", ".vbs", ".yml", ".yaml"}
        code |= {".js", ".mjs", ".cjs", ".ts", ".tsx", ".rs"}
        listed = subprocess.run(
            ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
            cwd=ROOT, capture_output=True, check=True,
        )
        scripts = [
            name
            for name in listed.stdout.decode("utf-8").split("\0")
            if (Path(name).suffix in code or name.startswith(".githooks/")) and name not in own
        ]
        self.assertIn("tools/inbox_schedule.py", scripts)
        offenders = []
        for script in scripts:
            text = (ROOT / script).read_text(encoding="utf-8", errors="replace")
            offenders += [(script, n) for n in names if n in text]
        self.assertEqual(offenders, [])


if __name__ == "__main__":
    unittest.main()
