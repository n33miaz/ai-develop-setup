"""The optional Windows scheduled task, with a fake scheduler."""

import contextlib
import io
import subprocess
import sys
import unittest
from pathlib import Path
from unittest import mock

import inbox
import inbox_schedule
from inbox_testkit import ROOT, InboxCase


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


if __name__ == "__main__":
    unittest.main()
