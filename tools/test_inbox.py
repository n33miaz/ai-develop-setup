"""Behaviour of the single-writer inbox, on temporary folders only."""

import contextlib
import datetime
import io
import json
import re
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

import inbox
import inbox_schedule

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
        own = {"tools/inbox.py", "tools/test_inbox.py"}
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


class FakeScheduler:
    def __init__(self):
        self.tasks, self.calls = {}, []

    def __call__(self, args):
        self.calls.append(args)
        verb, name = args[0], args[2]
        if verb == "/Query":
            return (0, self.tasks[name], "") if name in self.tasks else (1, "", "not found")
        if verb == "/Create":
            self.tasks[name] = Path(args[4]).read_bytes().decode("utf-16")
        else:
            del self.tasks[name]
        return 0, "", ""


class Schedule(InboxCase):
    def setUp(self):
        super().setUp()
        self.scheduler = FakeScheduler()
        for target, name, value in (
            (inbox_schedule, "run_schtasks", self.scheduler),
            (inbox_schedule, "supported", lambda: True),
            (inbox_schedule, "windowless_python", lambda: "C:\\Py Dir\\pythonw.exe"),
        ):
            patch = mock.patch.object(target, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        account = mock.patch.dict(inbox_schedule.os.environ, {"USERDOMAIN": "PC", "USERNAME": "someone"})
        account.start()
        self.addCleanup(account.stop)
        self.name = self.config["schedule"]["task_name"]

    def run_main(self, *command):
        argv = [part for name, path in self.paths.items() for part in ("--" + name, str(path))]
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = inbox.main(argv + list(command))
        return code, output.getvalue()

    def changes(self):
        return [args[0] for args in self.scheduler.calls if args[0] != "/Query"]

    def test_without_confirmation_nothing_is_changed(self):
        for command in (["register"], ["register", "--dry-run"]):
            code, output = self.run_main("schedule", *command)
            self.assertEqual(code, 0)
            self.assertIn("<Interval>PT60M</Interval>", output)
            self.assertIn("pythonw.exe</Command>", output)
            self.assertIn("nothing was changed", output)
        self.assertEqual(self.changes(), [])
        self.assertFalse(self.paths["store"].parent.exists())

    def test_register_then_remove(self):
        self.assertEqual(self.run_main("schedule", "register", "--yes")[0], 0)
        definition = self.scheduler.tasks[self.name]
        self.assertIn(str(self.paths["store"].resolve()), definition)
        self.assertIn("scheduled</Arguments>", definition)
        self.assertEqual(self.run_main("schedule", "remove")[0], 0)
        self.assertIn(self.name, self.scheduler.tasks)
        self.assertEqual(self.run_main("schedule", "remove", "--yes")[0], 0)
        self.assertEqual(self.scheduler.tasks, {})
        self.assertEqual(self.changes(), ["/Create", "/Delete"])
        saved = list(self.paths["store"].parent.glob("scheduled-task-*.xml"))
        self.assertEqual([p.read_bytes().decode("utf-16") for p in saved], [definition])

    def test_a_foreign_task_is_left_alone(self):
        self.scheduler.tasks[self.name] = "<Task>something else</Task>"
        for action in ("register", "remove"):
            self.assertEqual(self.run_main("schedule", action, "--yes")[0], 1)
        self.assertEqual(self.changes(), [])

    def test_interval_is_a_setting(self):
        config = self.folder / "custom.toml"
        text = (ROOT / "defaults" / "inbox.toml").read_text(encoding="utf-8")
        config.write_text(text.replace("interval_minutes = 60", "interval_minutes = 15"), encoding="utf-8")
        code, output = self.run_main("--config", str(config), "schedule", "register")
        self.assertEqual(code, 0)
        self.assertIn("<Interval>PT15M</Interval>", output)
        config.write_text(text.replace("interval_minutes = 60", "interval_minutes = 0"), encoding="utf-8")
        self.assertEqual(self.run_main("--config", str(config), "schedule", "register", "--yes")[0], 1)
        self.assertEqual(self.changes(), [])

    @unittest.skipUnless(sys.platform == "win32", "needs pythonw.exe")
    def test_scheduled_run_works_without_a_console(self):
        program = Path(sys.executable).with_name("pythonw.exe")
        self.add("done already", check_path=str(self.folder))
        config = self.folder / "quiet.toml"
        text = inbox.CONFIG.read_text(encoding="utf-8")
        config.write_text(text.replace('toast = "urgent"', 'toast = "off"'), encoding="utf-8")
        argv = [str(program), str(ROOT / "tools" / "inbox.py"), "--config", str(config)]
        for name, path in self.paths.items():
            argv += ["--" + name, str(path)]
        self.assertEqual(subprocess.run(argv + ["scheduled"], timeout=60).returncode, 0)
        self.assertEqual(self.states(), {"done already": "done"})

    def test_scheduled_run_checks_and_notifies(self):
        with mock.patch.object(inbox, "print_notify", return_value=0) as notify:
            self.assertEqual(self.run_main("scheduled"), (0, "scheduled: no inbox yet\n"))
            self.assertFalse(self.paths["store"].exists())
            self.add("done already", check_path=str(self.folder))
            self.assertEqual(self.run_main("scheduled")[0], 0)
            self.assertEqual(self.states(), {"done already": "done"})
            self.paths["store"].write_text("broken", encoding="utf-8")
            self.assertEqual(self.run_main("scheduled")[0], 1)
        self.assertEqual(notify.call_count, 2)


class WindowlessProgram(InboxCase):
    def test_the_task_never_falls_back_to_a_console_python(self):
        console = self.folder / "python.exe"
        with mock.patch.object(inbox_schedule.sys, "executable", str(console)):
            with self.assertRaises(inbox_schedule.ScheduleError):
                inbox_schedule.windowless_python()
            (self.folder / "pythonw.exe").write_bytes(b"")
            self.assertEqual(inbox_schedule.windowless_python(), str(self.folder / "pythonw.exe"))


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

    def test_default_priority_must_be_one_of_the_priorities(self):
        base = inbox.CONFIG.read_text(encoding="utf-8")
        text = base.replace('default_priority = "normal"', 'default_priority = "nope"')
        path = self.folder / "cfg_default_priority.toml"
        path.write_text(text, encoding="utf-8")
        with self.assertRaises(inbox.InboxError):
            inbox.load_config(path, overrides=self.paths)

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
