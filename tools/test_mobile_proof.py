"""Tests of the phone proof: its scripts with fake device tools, and the values its workflow copies from elsewhere."""

import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib
import unittest
import zlib
from pathlib import Path

from workflow_testkit import ROOT, WORKFLOWS

SCRIPTS = ROOT / "crates/shell/mobile-proof"
TEXT = "To open real terminals"
# For the cases that wait for the limit to pass. The others get one that no machine reaches, under the 60 s of a run.
SHORT = {"PROOF_LIMIT_SECONDS": "1"}


def png():
    """A whole picture of one pixel."""
    chunks = (b"IHDR", struct.pack(">2I5B", 1, 1, 8, 6, 0, 0, 0)), (b"IDAT", zlib.compress(bytes(5))), (b"IEND", b"")
    return b"\x89PNG\r\n\x1a\n" + b"".join(
        struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body)) for kind, body in chunks
    )


# The device: `turns` keeps each rotation asked for. From the turn number $BREAK_FROM on, a capture does $CAPTURE.
# A command that contains $BROKEN fails.
ADB = r"""
[[ "$*" != *"$BROKEN"* ]] || exit 1
turns=$(wc -l <"$STATE/turns")
capture() {
  if [ "$turns" -ge "$BREAK_FROM" ]; then
    case $CAPTURE in fails) exit 1 ;; empty) exit 0 ;; text) set -- echo "no display" ;;
      signature) set -- head -c 8 "$STATE/screen.png" ;;
      cut) set -- head -c -12 "$STATE/screen.png" ;;
      damaged) set -- sed 's/IDAT./IDATz/' "$STATE/screen.png" ;;
    esac
  fi
  "$@"
}
case "$*" in
  *"wm user-rotation lock"*) echo "${!#}" >>"$STATE/turns" ;;
  *"wm size"*) [ -z "$NO_SIZE" ] && echo "Physical size: 1080x2400" ;;
  *"getprop sys.boot_completed"*) echo 1 ;;
  *"am start"*) echo "TotalTime: 5" ;;
  *"pidof"*) [ "$turns" -ge "$CLOSE_FROM" ] || echo 42 ;;
  *"screencap -p"*) capture cat "$STATE/screen.png" ;;
  *"screencap"*) capture printf 0123456789abcdefPIXELPIX ;;
  *"cat /sdcard/ui.xml"*)
    [ -z "$BAD_TREE" ] || { echo "<h>$SCREEN_TEXT"; exit; }
    size='[1080,2400]'
    [ "$(tail -n 1 "$STATE/turns")" = 0 ] || size='[2400,1080]'
    echo "<h><node text=\"$SCREEN_TEXT\" package=\"local.ads.shell\" bounds=\"[0,0]$size\" />" \
      "<node text=\"Menu\" package=\"local.ads.shell\" bounds=\"[0,0][90,90]\" /></h>"
    ;;
esac
"""
XCRUN = r"""
[[ "$*" != *"$BROKEN"* ]] || exit 1
case "$*" in
  *"list devices"*) echo '{"devices": {"x.iOS-26-5": [{"udid": "U", "name": "iPhone 17"}]}}' ;;
  "simctl launch"*) echo "local.ads.shell: $APP_PID" ;;
  *screenshot*)
    case "${!#}" in
      *"/$NO_SHOT.png") exit 1 ;;
      *) echo PNG >"${!#}" ;;
    esac
    ;;
esac
"""
# `swiftc` leaves this reader in place of the real one: it finds the text in the first picture.
READER = r"""
if [ "$1" = --layout ]; then
  [ -s "$2" ] || exit "$BLIND"
  echo "  picture 1x1"
elif [ -n "$READ_ERROR" ]; then
  exit 2
else
  [ -n "$SCREEN_TEXT" ] && echo "$3 0"
fi
"""
# Goes before the reader: the first look finds no text and leaves a mark.
FIRST_LOOK = '[ "$1" = --layout ] || [ -e "$STATE/looked" ] || { : >"$STATE/looked"; exit 1; }\n'
SIPS = r"""
[ -z "$NO_TURN" ] || exit "$NO_TURN"
cp "$3" "$5"
"""


@unittest.skipUnless(sys.platform == "linux" and shutil.which("bash"), "the fake tools stand on a Linux shell")
class ProofScriptTest(unittest.TestCase):
    def run_proof(self, script, arguments, tools, **env):
        """Exit code of the script, the lines of `result.txt` and the names of the files it left."""
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for name in ("bin", "sdk/emulator", "sdk/cmdline-tools/latest/bin", "app", "tmp"):
                (root / name).mkdir(parents=True)
            (root / "turns").touch()
            (root / "screen.png").write_bytes(png())
            (root / "app.apk").write_text("apk", encoding="utf-8")
            places = {
                "emulator": root / "sdk/emulator/emulator",
                "avdmanager": root / "sdk/cmdline-tools/latest/bin/avdmanager",
            }
            # `avdmanager` reads the answer piped to it: left unread, the pipe can break and stop the script.
            for name, body in {"sleep": "", "emulator": "", "avdmanager": "cat >/dev/null", **tools}.items():
                path = places.get(name, root / "bin" / name)
                path.write_text(f"#!/usr/bin/env bash\n{body}\n", encoding="utf-8")
                path.chmod(0o755)
            env = {
                "PATH": f"{root / 'bin'}{os.pathsep}{os.environ['PATH']}", "HOME": folder, "TMPDIR": str(root / "tmp"),
                "STATE": folder, "ANDROID_HOME": str(root / "sdk"), "RUNNER_TEMP": str(root / "tmp"),
                "PROOF_TEXT": TEXT, "PROOF_LIMIT_SECONDS": "30", "SCREEN_TEXT": f"Sample. {TEXT}, start", **env,
            }
            arguments = [str(root / argument) for argument in arguments]
            done = subprocess.run(
                ["bash", str(SCRIPTS / script), *arguments, str(root / "out")],
                env=env, cwd=folder, capture_output=True, text=True, timeout=60,
            )
            result = (root / "out/result.txt").read_text(encoding="utf-8")
            files = {path.name for path in (root / "out").iterdir()}
            return done.returncode, result.splitlines(), files

    def android(self, capture="works", break_from=0, before="", **env):
        env = {"CAPTURE": capture, "BREAK_FROM": str(break_from), "CLOSE_FROM": "99", "NO_SIZE": "", "BROKEN": "none", "BAD_TREE": "", **env}
        return self.run_proof("android.sh", ["app.apk", "image"], {"adb": before + ADB}, **env)

    def ios(self, before="", reader="", tools=None, **env):
        swiftc = f"cat >\"${{!#}}\" <<'READER'\n#!/usr/bin/env bash\n{reader}{READER}READER\nchmod +x \"${{!#}}\""
        tools = {
            "xcrun": before + XCRUN, "swiftc": swiftc, "sips": SIPS, "stat": "echo 1",
            **dict.fromkeys(("ditto", "open", "perl", "osascript"), ""), **(tools or {}),
        }
        env = {
            "APP_PID": str(os.getpid()), "NO_SHOT": "none", "NO_TURN": "", "BLIND": "1", "BROKEN": "none",
            "READ_ERROR": "", **env,
        }
        return self.run_proof("ios.sh", ["app"], tools, **env)

    def assert_failed(self, answer, message):
        code, result, _ = answer
        self.assertEqual(code, 1, result)
        self.assertEqual(result[-1], f"FAILED: {message}")

    def test_android_opens(self):
        code, result, files = self.android()
        self.assertEqual((code, result[-1]), (0, "OPENED"), result)
        self.assertIn("touch on Menu: 0% of the screen changed", result)
        self.assertLessEqual({"portrait.png", "landscape.png", "touch-menu.png", "touch-terminal.png"}, files)

    def test_android_extra_steps_never_decide_the_result(self):
        # Turn 3 is the one back to portrait, where the extra steps start.
        for label, env in {
            "capture fails": {"capture": "fails", "break_from": 3},
            "capture is empty": {"capture": "empty", "break_from": 3},
            "size of the screen unknown": {"NO_SIZE": "1"},
            "touch fails": {"BROKEN": "input tap"},
        }.items():
            with self.subTest(label):
                code, result, _ = self.android(**env)
                self.assertEqual((code, result[-1]), (0, "OPENED"), result)
                self.assertTrue(any(line.startswith("extra step not finished: ") for line in result), result)
                if "capture" in env:
                    self.assertFalse(any("of the screen changed" in line for line in result), result)
                else:
                    self.assertIn("extra step not finished: touch_terminal", result)
                    self.assertFalse(any(line.startswith("keyboard after") for line in result), result)

    def test_android_fails_when_the_app_closes_in_the_extra_steps(self):
        for capture in ("works", "fails"):
            with self.subTest(capture):
                answer = self.android(capture, 3, CLOSE_FROM="3")
                self.assert_failed(answer, "the app closed by itself (end of the run)")

    def test_android_says_why_it_failed_without_a_picture(self):
        for capture in ("fails", "empty", "text", "signature", "cut", "damaged"):
            with self.subTest(capture):
                self.assert_failed(
                    self.android(capture, SCREEN_TEXT="x", **SHORT), "the interface text did not appear in 1 s"
                )
                self.assert_failed(self.android(capture), "no picture in portrait")
                self.assert_failed(self.android(capture, 2), "no picture in landscape")

    def assert_stopped_at(self, answer, command):
        code, result, _ = answer
        self.assertNotEqual(code, 0, result)
        self.assertEqual([line for line in result if line.startswith(("FAILED: ", "OPENED"))], result[-1:])
        self.assertIn(command, result[-1])

    def test_android_names_the_command_that_stopped_it(self):
        for label, env, command in (
            ("setting", {"BROKEN": "hide_error_dialogs"}, "adb shell settings put"),
            ("install", {"BROKEN": "install"}, "adb install"),
            ("start", {"BROKEN": "am start"}, "adb shell am start"),
            ("page tree", {"BAD_TREE": "1"}, "ui.xml"),
            ("no text to look for", {"PROOF_TEXT": ""}, "PROOF_TEXT"),
        ):
            with self.subTest(label):
                self.assert_stopped_at(self.android(**env), command)

    def test_ios_names_the_command_that_stopped_it(self):
        for label, env, command in (
            ("boot", {"BROKEN": "simctl boot"}, "xcrun simctl boot"),
            ("install", {"BROKEN": "simctl install"}, "xcrun simctl install"),
            ("launch", {"BROKEN": "simctl launch"}, "xcrun simctl launch"),
            ("no text to look for", {"PROOF_TEXT": ""}, "PROOF_TEXT"),
        ):
            with self.subTest(label):
                self.assert_stopped_at(self.ios(**env), command)

    def test_ios_says_when_the_reader_fails(self):
        # The limit is over before the first look, which happens all the same.
        late = '[[ "$*" != *"simctl launch"* ]] || /bin/sleep 1\n'
        answer = self.ios(before=late, READ_ERROR="1", **SHORT)
        self.assertIn("the reader of the pictures failed (2)", answer[1])
        self.assert_failed(answer, "the interface text or its picture did not appear in 1 s")

    def test_ios_opens(self):
        code, result, files = self.ios()
        self.assertEqual((code, result[-1]), (0, "OPENED"), result)
        self.assertLessEqual({"portrait.png", "landscape.png"}, files)

    def test_ios_fails_without_its_picture(self):
        # The script has to notice by itself, even with a reader that takes any picture.
        for shape in ("portrait", "landscape"):
            with self.subTest(shape):
                code, result, _ = self.ios(NO_SHOT=shape, BLIND="0")
                self.assertEqual(code, 1, result)
                self.assertIn(f"no picture in {shape}", result)
                self.assertTrue(result[-1].startswith("FAILED: "), result)
        self.assertEqual(self.ios(NO_TURN="1", BLIND="0")[0], 1)
        # `sips` can also end well without writing the picture: then the reader notices.
        self.assertEqual(self.ios(NO_TURN="0")[0], 1)

    def test_ios_says_when_the_text_never_shows(self):
        self.assert_failed(self.ios(SCREEN_TEXT="", **SHORT), "the interface text or its picture did not appear in 1 s")

    def interval(self, result):
        line = next(line for line in result if line.startswith("start to drawn interface: "))
        return tuple(map(int, re.search(r"between (\d+) and (\d+) ms", line).groups()))

    def test_android_does_not_take_landscape_for_portrait(self):
        always_landscape = '[[ "$*" != *"wm user-rotation lock"* ]] || { echo 1 >>"$STATE/turns"; exit; }\n'
        self.assert_failed(self.android(before=always_landscape), "the interface did not show in portrait")

    def test_android_rejects_a_text_seen_after_the_limit(self):
        slow = '[[ "$*" != *"cat /sdcard/ui.xml"* ]] || /bin/sleep 2\n'
        self.assert_failed(self.android(before=slow, **SHORT), "the interface text did not appear in 1 s")

    def test_ios_rejects_a_picture_taken_after_the_limit(self):
        slow = '[[ "$*" != *screenshot* ]] || /bin/sleep 2\n'
        self.assert_failed(self.ios(before=slow, **SHORT), "the interface text or its picture did not appear in 1 s")

    def test_ios_counts_the_limit_only_with_its_own_clock(self):
        # That clock stands still while the first look, without the text, crosses a second of the machine.
        clock = f'[[ "$*" != *time.monotonic* ]] || {{ echo 1000; exit; }}\nexec "{sys.executable}" "$@"'
        second_look = '[ "$1" = --layout ] || [ -e "$STATE/looked" ] || { : >"$STATE/looked"; /bin/sleep 1; exit 1; }\n'
        code, result, _ = self.ios(reader=second_look, tools={"python3": clock}, **SHORT)
        self.assertEqual((code, result[-1]), (0, "OPENED"), result)

    def test_ios_limit_ignores_a_change_of_the_time_of_day(self):
        # The time of day jumps one hour ahead between the first look and the second.
        clock = f"""exec "{sys.executable}" -c 'import os, sys, time
real = time.time
time.time = lambda: real() + 3600 * os.path.exists(os.environ["STATE"] + "/looked")
exec(sys.argv[1])' "$2\""""
        code, result, _ = self.ios(reader=FIRST_LOOK, tools={"python3": clock})
        self.assertEqual((code, result[-1]), (0, "OPENED"), result)

    def test_ios_ends_when_the_clock_gives_no_time(self):
        for moment, broken in (("first use", "true"), ("after the first look", '[ -e "$STATE/looked" ]')):
            for answer, status in (("fails", 1), ("is empty", 0)):
                with self.subTest(moment, answer=answer):
                    clock = f'[[ "$*" != *"import time"* ]] || ! {broken} || exit {status}\nexec "{sys.executable}" "$@"'
                    self.assert_failed(
                        self.ios(reader=FIRST_LOOK, tools={"python3": clock}), "the clock of the proof gave no time"
                    )

    def test_android_interval_starts_at_zero_without_a_look_that_missed(self):
        slow = '[[ "$*" != *"am start"* ]] || /bin/sleep 1\n'
        code, result, _ = self.android(before=slow)
        self.assertEqual(code, 0, result)
        self.assertEqual(self.interval(result)[0], 0, result)

    def test_ios_interval_ends_when_the_picture_was_taken(self):
        slow = '[[ "$*" != *screenshot* ]] || /bin/sleep 0.5\n'
        code, result, _ = self.ios(before=slow)
        self.assertEqual(code, 0, result)
        self.assertGreaterEqual(self.interval(result)[1], 500, result)

    def test_android_uses_only_the_emulator_it_started(self):
        other_device = (
            '[ "$1" != devices ] || { printf "emulator-5554\\tdevice\\n"; exit; }\n'
            '[ "$ANDROID_SERIAL" = emulator-5556 ] || exit 1\n'
        )
        code, result, _ = self.android(before=other_device, ANDROID_SERIAL="emulator-5554")
        self.assertEqual((code, result[-1]), (0, "OPENED"), result)

    def test_ios_shuts_down_only_the_simulator_it_booted(self):
        note = '[[ "$*" != *shutdown* ]] || : >"$STATE/out/shutdown"\n'
        self.assertIn("shutdown", self.ios(before=note)[2])
        self.assertNotIn("shutdown", self.ios(before=note, BROKEN="simctl boot")[2])

    def test_ios_fails_when_the_saved_picture_lost_the_text(self):
        changed = '[[ "$*" != *screenshot*/portrait.png ]] || { echo GONE >"${!#}"; exit; }\n'
        blind = '[ "$1" = --layout ] || ! grep -q GONE "$3" || exit 1\n'
        code, result, _ = self.ios(before=changed, reader=blind)
        self.assertEqual(code, 1, result)
        self.assertIn("no picture in portrait", result)

    def test_ios_interval_ignores_a_screenshot_that_failed(self):
        late = '[[ "$*" != *"simctl launch"* ]] || /bin/sleep 0.5\n'
        failed_once = (
            '[[ "$*" != *screenshot*/portrait.????/* ]] || [ -e "$STATE/failed" ] || '
            '{ : >"$STATE/failed"; echo >"${!#}"; exit 1; }\n'
        )
        code, result, _ = self.ios(before=late + failed_once)
        self.assertEqual(code, 0, result)
        self.assertEqual(self.interval(result)[0], 0, result)


class CopiedValuesTest(unittest.TestCase):
    """The proof does not run when only these sources change, so this test tells when a copy is left behind."""

    def value(self, name):
        text = (WORKFLOWS / "mobile-proof.yml").read_text(encoding="utf-8")
        return re.search(rf'^  {name}: "([^"]+)"$', text, re.M)[1]

    def test_tauri_cli_follows_the_locked_tauri(self):
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
        [tauri] = [package["version"] for package in lock["package"] if package["name"] == "tauri"]
        # The last number may differ: some versions of the library have no CLI of the same number.
        self.assertEqual(self.value("TAURI_CLI_VERSION").split(".")[:2], tauri.split(".")[:2])

    def test_proof_text_is_in_the_english_notice(self):
        messages = (ROOT / "ui/src/i18n/messages.ts").read_text(encoding="utf-8")
        english = messages.split("export const en", 1)[1]
        notice = re.search(r"""'notice\.sample':\s*(['"])(.*?)\1,\n""", english)[2]
        self.assertIn(self.value("PROOF_TEXT"), notice)


if __name__ == "__main__":
    unittest.main()
