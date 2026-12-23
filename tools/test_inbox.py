"""Behaviour of the single-writer inbox, on temporary folders only."""

import contextlib
import io
import json
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import inbox

ROOT = Path(__file__).resolve().parent.parent


class InboxCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.paths = {
            "store": self.folder / "data" / "inbox.json",
            "markdown": self.folder / "tasks.md",
            "lock": self.folder / "data" / "inbox.lock",
        }
        self.config = inbox.load_config(overrides=self.paths)

    def add(self, text, **kwargs):
        return inbox.add(self.config, text, **kwargs)[0]

    def markdown(self):
        return self.paths["markdown"].read_text(encoding="utf-8")

    def write(self, text):
        self.paths["markdown"].write_text(text, encoding="utf-8")

    def edit(self, old, new):
        text = self.markdown()
        self.assertIn(old, text)
        self.write(text.replace(old, new))

    def delete_lines(self, *words):
        kept = [line for line in self.markdown().splitlines() if not any(w in line for w in words)]
        self.write("\n".join(kept) + "\n")

    def states(self):
        store = json.loads(self.paths["store"].read_text(encoding="utf-8"))
        return {i["text"]: i["state"] for i in store["items"]}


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
        own = {"inbox.py", "test_inbox.py"}
        offenders = []
        for folder in ("tools", ".github"):
            for path in (ROOT / folder).rglob("*"):
                if path.suffix in (".py", ".sh", ".ps1", ".yml") and path.name not in own:
                    text = path.read_text(encoding="utf-8", errors="replace")
                    offenders += [(path.name, n) for n in names if n in text]
        self.assertEqual(offenders, [])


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


class AuditRegressions(InboxCase):
    def test_rebuilt_store_does_not_reuse_marker_ids(self):
        self.write("# Owner tasks <!-- inbox-rev:5 -->\n\n- [ ] !normal two <!-- inbox:2 -->\n- [ ] !normal three <!-- inbox:3 -->\n")
        inbox.sync(self.config)
        store = json.loads(self.paths["store"].read_text(encoding="utf-8"))
        self.assertTrue(all(i["id"] > 3 for i in store["items"]))
        self.assertGreater(store["next_id"], 3)

    def test_headerless_file_keeps_new_task_matching_a_closed_one(self):
        self.write("renew cert\n")
        inbox.sync(self.config)
        ident = json.loads(self.paths["store"].read_text(encoding="utf-8"))["items"][0]["id"]
        inbox.finish(self.config, ident, "done")
        self.write("renew cert\n")
        inbox.sync(self.config)
        self.assertIn("renew cert", self.markdown())

    def test_stale_header_keeps_new_task_matching_a_closed_hand_written_one(self):
        self.add("base")
        stale = self.markdown()
        self.write(self.markdown() + "renew cert\n")
        inbox.sync(self.config)
        inbox.finish(self.config, 2, "done")
        self.write(stale + "renew cert\n")
        inbox.sync(self.config)
        self.assertIn("renew cert", self.markdown())

    def test_broken_config_and_store_are_refused_cleanly(self):
        folder = self.folder
        cases = {
            "[[[invalid": "not valid",
            "[sync]\nwrite_attempts = 0\n": "write_attempts",
            "[sync]\nmax_removed_lines = -1\n": "max_removed_lines",
            "[check]\ndenied_path_pattern = \"[unclosed\"\n": "denied_path_pattern",
        }
        base = (inbox.CONFIG).read_text(encoding="utf-8")
        for index, (patch, word) in enumerate(cases.items()):
            if patch.startswith("[["):
                text = patch
            else:
                section = patch.split("]")[0] + "]"
                key = patch.split("]\n")[1].split("=")[0].strip()
                text = re.sub(r"(?m)^%s = .*$" % key, patch.split("]\n")[1].rstrip(), base)
            path = folder / ("bad%d.toml" % index)
            path.write_text(text, encoding="utf-8")
            with self.assertRaises(inbox.InboxError, msg=word):
                inbox.load_config(path, overrides=self.paths)
        for bad in ('{"version": 1, "items": []}', '{"version": true, "revision": 0, "next_id": 1, "items": []}'):
            self.paths["store"].parent.mkdir(parents=True, exist_ok=True)
            self.paths["store"].write_text(bad, encoding="utf-8")
            with self.assertRaises(inbox.InboxError):
                inbox.load_store(self.paths["store"])

    def test_config_values_are_validated_as_a_class(self):
        base = inbox.CONFIG.read_text(encoding="utf-8")
        cases = {
            "no lock path": re.sub(r"(?m)^lock = .*$\n", "", base),
            "nan timeout": base.replace("lock_timeout_seconds = 10.0", "lock_timeout_seconds = nan"),
            "negative timeout": base.replace("lock_timeout_seconds = 10.0", "lock_timeout_seconds = -1"),
            "string timeout": base.replace("lock_timeout_seconds = 10.0", 'lock_timeout_seconds = "5"'),
            "no timeout": base.replace("lock_timeout_seconds = 10.0\n", ""),
            "multiline title": base.replace('title = "Owner tasks"', 'title = """Owner\ntasks"""'),
            "comment title": base.replace('title = "Owner tasks"', 'title = "a <!-- b"'),
            "string priorities": re.sub(r"(?m)^priorities = .*$", 'priorities = "normal"', base),
            "spaced priority": re.sub(r"(?m)^priorities = .*$", 'priorities = ["normal", "very high"]', base),
        }
        for index, (name, text) in enumerate(cases.items()):
            path = self.folder / ("cfg%d.toml" % index)
            path.write_text(text, encoding="utf-8")
            overrides = dict(self.paths)
            if name == "no lock path":
                overrides["lock"] = None
            with self.assertRaises(inbox.InboxError, msg=name):
                inbox.load_config(path, overrides=overrides)

    def test_store_schema_and_bounds_are_validated(self):
        good = {"id": 1, "text": "a", "priority": "normal", "due": None, "state": "open"}
        cases = {
            "negative next_id": {"next_id": -2, "items": []},
            "zero next_id": {"next_id": 0, "items": []},
            "negative revision": {"revision": -1, "items": []},
            "bad rendered_rev": {"rendered_rev": "bad", "items": []},
            "empty item": {"items": [{}]},
            "non-dict item": {"items": ["x"]},
            "duplicate ids": {"items": [good, dict(good)]},
            "bad state": {"items": [dict(good, state="weird")]},
            "bad check": {"items": [dict(good, check={"path": 3})]},
            "non-int id": {"items": [dict(good, id="1")]},
            "missing due": {"items": [{k: v for k, v in good.items() if k != "due"}]},
            "null check": {"items": [dict(good, check=None)]},
            "empty check path": {"items": [dict(good, check={"path": " "})]},
            "non-string pattern": {"items": [dict(good, check={"path": "x", "pattern": 123})]},
            "null pattern": {"items": [dict(good, check={"path": "x", "pattern": None})]},
        }
        self.paths["store"].parent.mkdir(parents=True, exist_ok=True)
        for name, patch in cases.items():
            store = {"version": 1, "revision": 0, "next_id": 5, "items": []}
            store.update(patch)
            self.paths["store"].write_text(json.dumps(store), encoding="utf-8")
            with self.assertRaises(inbox.InboxError, msg=name):
                inbox.load_store(self.paths["store"])
        store = {"version": 1, "revision": 0, "next_id": 5, "rendered_rev": 0, "items": [good]}
        self.paths["store"].write_text(json.dumps(store), encoding="utf-8")
        self.assertEqual(inbox.load_store(self.paths["store"])["items"], [good])

    def test_empty_check_path_is_refused(self):
        for value in ("", "   "):
            with self.assertRaises(inbox.InboxError):
                inbox.add(self.config, "wait for file", check_path=value)

    def test_reopen_at_current_revision_gets_a_new_fence(self):
        self.add("item")
        self.edit("- [ ] !normal item", "- [x] !normal item")
        inbox.sync(self.config)
        empty = self.markdown()
        self.write(empty + "\n- [ ] !normal item <!-- inbox:1 -->\n")
        inbox.sync(self.config)
        self.write(empty)
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"item": "open"})

    def test_denied_path_is_not_resolved_on_disk(self):
        with mock.patch.object(inbox.os.path, "realpath", side_effect=AssertionError("probed")):
            self.assertTrue(inbox.denied(str(self.folder / "auth.json"), self.config))


if __name__ == "__main__":
    unittest.main()
