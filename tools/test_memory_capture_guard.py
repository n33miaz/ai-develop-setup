import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import memory_capture_guard as guard  # noqa: E402

GUARD = Path(__file__).with_name("memory_capture_guard.py")

FAKE_HOOK = """\
import os, sys
data = sys.stdin.buffer.read()
with open(os.environ["FAKE_HOOK_LOG"], "ab") as log:
    log.write(data + b"\\n--\\n")
sys.stdout.write("recorded:%d" % len(data))
sys.stderr.write("")
sys.exit(int(os.environ.get("FAKE_HOOK_EXIT", "0")))
"""

WORK = "C:\\work\\Acme"
OTHER = "D:\\clients\\Beta"

# The same tables as in `crates/core/tests/memory_layers.rs`.
CITED = [
    "see C:\\work\\Acme\\src\\a.py",
    "C:/work/Acme/src",
    r'{"cwd": "C:\\work\\Acme\\src"}',
    r'{"cwd": "\u0043:/work/Acme"}',
    "/c/work/Acme/x",
    "/mnt/c/work/Acme",
    "/cygdrive/c/work/acme/x",
    "\\\\host\\c$\\work\\Acme\\x",
    "\\\\wsl$\\Ubuntu\\mnt\\c\\work\\Acme",
    "\\\\wsl.localhost\\Ubuntu\\mnt\\c\\work\\Acme",
    "/run/desktop/mnt/host/c/work/Acme",
    "/home/u/.tool/projects/-mnt-c-work-Acme/s.jsonl",
    "/home/u/.tool/projects/C--work-Acme/s.jsonl",
    "/home/u/.tool/projects/C--work-Acme-src/s.jsonl",
    "c:\\WORK\\acme",
    "file:///C:/work/Acme",
    "it is in C:\\work\\Acme.",
    "C:/work./Acme/src",
    r'{"cwd": "C:\\work.\\Acme"}',
    "/mnt/c/work./Acme",
    "C:/work/./Acme/src",
    "C:/work /Acme/src",
    r'{"cwd": "C:\\work . \\Acme"}',
    "/mnt/c/work /Acme",
]

LOOKALIKES = [
    "C:\\work\\Acme2\\x",
    "C:/work/Acme-old/x",
    "C:\\\\work\\\\Acme_copy",
    "/mnt/c/work/Acmeish",
    "\\\\host\\c$\\work\\Acmeish",
    "/srv/c/work/Acme",
    "/home/u/.tool/projects/C--work-Acme2/s.jsonl",
    "XC:\\work\\Acme",
    "C:/work/Acme.old",
    "C:/work.old/Acme",
    "C:/work old/Acme",
    "C:/work/../Acme",
]

# Folders judged with the entry `/corp`, which names no drive.
WITHOUT_DRIVE = [
    ("/corp", True),
    ("/corp/app", True),
    ("C:/corp", True),
    ("d:\\Corp\\app", True),
    ("C:/corp./app", True),
    ("\\\\?\\C:\\corp\\app", True),
    ("C:/corp2", False),
    ("C:/corp-old/app", False),
    ("C:/dev/corp", False),
    ("/srv/corp", False),
    ("/mnt/c/dev/corp", False),
]

# A folder, a text and whether the text has the dashed name of the folder, as written or without
# the final dots and spaces.
DASHED = [
    ("/home/u/Acme Inc./app", "/home/u/.tool/projects/-home-u-Acme-Inc--app", True),
    ("/home/u/Acme Inc./app", "/home/u/.tool/projects/-home-u-Acme-Inc-app", True),
    ("/srv/a /corp", "-srv-a--corp", True),
    ("/srv/a /corp", "-srv-a-corp", True),
    ("/srv/a /corp", "-srv-a--corp-src", True),
    ("C:/work./Acme", "D:/projects/C--work--Acme", True),
    ("/srv/a /corp", "-srv-a--corp2", False),
    ("/srv/a /corp", "-srv-a---corp", False),
    ("/srv/a/corp", "-srv-a--corp", False),
]

# Spellings of the guarded folder itself.
ENTRIES = [
    "C:/work/Acme",
    " c:\\WORK\\.\\acme\\ ",
    "\\\\?\\C:\\work\\Acme",
    " \\\\?\\c:\\work\\acme\\",
    "//?/C:/work/Acme",
    "/c/work/Acme",
    "/mnt/c/work/Acme",
    "/cygdrive/c/work/Acme",
    "/mnt/host/c/work/Acme",
    "C:\\work.\\Acme.",
    "C:\\work \\Acme",
]


def event(**fields):
    return json.dumps({"hook_event_name": "UserPromptSubmit", **fields})


class GuardTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.hook = self.base / "fake_hook.py"
        self.hook.write_text(FAKE_HOOK)
        self.log = self.base / "log.bin"
        self.neutral = self.base / "neutral"
        self.neutral.mkdir()

    def run_guard(self, payload, folders=WORK, cwd=None, extra_env=None, command="default"):
        env = {k: v for k, v in os.environ.items() if not k.startswith("ADS_CAPTURE_GUARD")}
        env.pop("CLAUDE_PROJECT_DIR", None)
        env["FAKE_HOOK_LOG"] = str(self.log)
        if folders is not None:
            env["ADS_CAPTURE_GUARD_FOLDERS"] = folders
        env.update(extra_env or {})
        if command == "default":
            command = [sys.executable, str(self.hook)]
        args = [sys.executable, "-I", str(GUARD), "--", *command]
        return subprocess.run(
            args, input=payload.encode(), capture_output=True, cwd=cwd or self.neutral, env=env, timeout=60
        )

    def forwarded(self):
        return self.log.read_bytes() if self.log.exists() else b""

    def assert_dropped(self, payload, **kwargs):
        done = self.run_guard(payload, **kwargs)
        self.assertEqual((done.returncode, done.stdout, done.stderr), (0, b"", b""))
        self.assertEqual(self.forwarded(), b"")

    def assert_forwarded(self, payload, **kwargs):
        done = self.run_guard(payload, **kwargs)
        self.assertEqual(done.returncode, 0)
        self.assertEqual(self.forwarded(), payload.encode() + b"\n--\n")
        return done

    def test_clean_event_is_forwarded_untouched(self):
        payload = event(prompt="hello  ", cwd=str(self.neutral)) + "\n"
        done = self.assert_forwarded(payload)
        self.assertEqual(done.stdout, f"recorded:{len(payload.encode())}".encode())

    def test_non_json_bytes_are_forwarded_untouched(self):
        self.assert_forwarded("not json \u00e9 at all")

    def test_exit_code_and_output_pass_through(self):
        done = self.run_guard(event(prompt="x"), extra_env={"FAKE_HOOK_EXIT": "7"})
        self.assertEqual(done.returncode, 7)
        self.assertTrue(done.stdout.startswith(b"recorded:"))

    def test_inactive_when_no_folders(self):
        self.assert_forwarded(event(prompt=WORK), folders="")
        self.log.unlink()
        self.assert_forwarded(event(prompt=WORK), folders=None)

    def test_drop_current_directory_inside_folder(self):
        guarded = self.base / "work" / "Acme"
        (guarded / "src").mkdir(parents=True)
        self.assert_dropped(event(prompt="x"), folders=str(guarded), cwd=guarded / "src")

    def test_drop_project_directory_variable(self):
        self.assert_dropped(
            event(prompt="x"), extra_env={"CLAUDE_PROJECT_DIR": WORK + "\\app"}
        )

    def test_project_directory_variable_names_are_a_parameter(self):
        self.assert_dropped(
            event(prompt="x"),
            extra_env={"MY_DIR": "C:/work/Acme", "ADS_CAPTURE_GUARD_DIR_VARS": "OTHER;MY_DIR"},
        )

    def test_every_spelling_is_dropped(self):
        for text in CITED:
            with self.subTest(text=text):
                self.assert_dropped(text)

    def test_lookalike_folder_is_not_dropped(self):
        for text in LOOKALIKES:
            with self.subTest(text=text):
                if self.log.exists():
                    self.log.unlink()
                self.assert_forwarded(text)

    def test_every_spelling_of_the_guarded_folder_is_the_same_folder(self):
        for entry in ENTRIES:
            matchers = guard.build_matchers([entry])
            for text in CITED:
                with self.subTest(entry=entry, text=text):
                    self.assertTrue(guard.mentions(matchers, guard.event_text(text.encode())))
            for text in LOOKALIKES:
                with self.subTest(entry=entry, text=text):
                    self.assertFalse(guard.mentions(matchers, guard.event_text(text.encode())))

    def test_a_guarded_folder_without_a_drive_covers_that_folder_on_any_drive(self):
        matchers = guard.build_matchers(["/corp"])
        for folder, inside in WITHOUT_DRIVE:
            with self.subTest(folder=folder):
                self.assertEqual(guard.inside(matchers, folder), inside)

    def test_a_folder_name_that_ends_in_a_space_matches_itself(self):
        for folder in ["/srv/a /corp", "/srv/a . /corp"]:
            matchers = guard.build_matchers([folder])
            for text in [folder, "/srv/a /corp/app", "/srv/a/corp"]:
                with self.subTest(folder=folder, text=text):
                    self.assertTrue(guard.mentions(matchers, text))
            self.assertFalse(guard.mentions(matchers, "/srv/a b/corp"))

    def test_the_dashed_name_of_a_folder_is_read_as_written_and_without_final_dots(self):
        for folder, text, cited in DASHED:
            with self.subTest(folder=folder, text=text):
                self.assertEqual(guard.mentions(guard.build_matchers([folder]), text), cited)

    def test_a_drive_root_covers_its_mount_forms(self):
        for entry in ["C:\\", "C:/", "\\\\?\\C:\\", "/c", "/mnt/c/"]:
            matchers = guard.build_matchers([entry])
            for text in ["C:\\dev", "/mnt/c", "/c", "/cygdrive/c/dev", "/mnt/host/c", "\\\\host\\c$"]:
                with self.subTest(entry=entry, text=text):
                    self.assertTrue(guard.mentions(matchers, text))
            for text in ["D:\\dev", "/mnt/d", "/mnt/cache", "/dev/c"]:
                with self.subTest(entry=entry, text=text):
                    self.assertFalse(guard.mentions(matchers, text))

    def test_a_guarded_folder_that_the_policy_refuses_drops_every_event(self):
        for entry in ["\\\\.\\C:\\corp", "\\??\\C:\\corp", "\\\\?\\UNC\\server\\share", "C:/.."]:
            with self.subTest(entry=entry):
                self.assert_dropped(event(prompt="x"), folders=entry)

    def test_lookalike_current_directory_is_not_dropped(self):
        look = self.base / "work" / "Acme2"
        look.mkdir(parents=True)
        self.assert_forwarded(event(prompt="x"), folders=str(self.base / "work" / "Acme"), cwd=look)

    def test_two_guarded_folders(self):
        both = f"{WORK};{OTHER}"
        self.assert_dropped(event(cwd="C:\\work\\Acme"), folders=both)
        self.assert_dropped(event(cwd="D:/clients/Beta/x"), folders=both)
        self.assert_dropped(event(cwd="/d/clients/Beta"), folders=f" ;{both};")
        self.assert_forwarded(event(cwd="E:\\other"), folders=both)

    def test_missing_hook_command_does_not_break_the_caller(self):
        done = self.run_guard(event(prompt="x"), command=[str(self.base / "no-such-hook")])
        self.assertEqual((done.returncode, done.stdout), (0, b""))
        done = self.run_guard(event(prompt="x"), command=[])
        self.assertEqual((done.returncode, done.stdout), (0, b""))

    def test_hook_command_from_parameter(self):
        done = self.run_guard(
            event(prompt="x"),
            command=[],
            extra_env={"ADS_CAPTURE_GUARD_HOOK": f'"{sys.executable}" "{self.hook}"'},
        )
        self.assertTrue(done.stdout.startswith(b"recorded:"))

    def test_fail_closed_on_internal_error(self):
        # A guarded entry that cannot be turned into a matcher must drop the event, not forward it.
        done = self.run_guard(event(prompt="x"), folders="\\")
        self.assertEqual((done.returncode, done.stdout, done.stderr), (0, b"", b""))
        self.assertEqual(self.forwarded(), b"")


class CheckModeTest(unittest.TestCase):
    RECORDER = "recorder-cli hook run"

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)

    def settings(self, name, commands):
        entries = [{"matcher": "", "hooks": [{"type": "command", "command": c}]} for c in commands]
        path = self.base / name
        path.write_text(json.dumps({"hooks": {"UserPromptSubmit": entries}, "other": "recorder-cli hook run"}))
        return str(path)

    def check(self, *files, recorder=RECORDER):
        env = {k: v for k, v in os.environ.items() if not k.startswith("ADS_CAPTURE_GUARD")}
        if recorder is not None:
            env["ADS_CAPTURE_GUARD_HOOK"] = recorder
        return subprocess.run(
            [sys.executable, "-I", str(GUARD), "--check", *files],
            capture_output=True, text=True, env=env, timeout=60,
        )

    def test_reports_direct_recorder_calls(self):
        bad = self.settings("bad.json", [f'"{self.RECORDER}" --x', "unrelated"])
        done = self.check(bad)
        self.assertEqual(done.returncode, 1)
        self.assertIn("UserPromptSubmit", done.stdout)
        self.assertIn("calls the recorder directly", done.stdout)
        self.assertNotIn("unrelated", done.stdout)

    def test_guarded_entries_pass(self):
        ok = self.settings("ok.json", [f"python tools/memory_capture_guard.py -- {self.RECORDER}"])
        done = self.check(ok)
        self.assertEqual((done.returncode, done.stdout), (0, ""))

    def test_mixed_files_report_only_the_bad_one(self):
        ok = self.settings("ok.json", ["echo hi"])
        bad = self.settings("bad.json", [self.RECORDER])
        done = self.check(ok, bad)
        self.assertEqual(done.returncode, 1)
        self.assertIn("bad.json", done.stdout)
        self.assertNotIn("ok.json", done.stdout)

    def test_unreadable_file_and_missing_parameter_are_errors(self):
        self.assertEqual(self.check(str(self.base / "missing.json")).returncode, 2)
        ok = self.settings("ok.json", ["echo hi"])
        self.assertEqual(self.check(ok, recorder=None).returncode, 2)
        self.assertEqual(self.check().returncode, 2)


if __name__ == "__main__":
    unittest.main()
