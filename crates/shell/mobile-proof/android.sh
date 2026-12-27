#!/usr/bin/env bash
# Opens the debug APK in an emulator and fails unless the interface draws `PROOF_TEXT`.
# usage: android.sh <apk> <system image> <output folder>
set -euo pipefail

apk=$1 image=$2 out=$3
app=local.ads.shell
mkdir -p "$out"
: >"$out/result.txt"

now() { date +%s%3N; }
report() { echo "$1" | tee -a "$out/result.txt"; }
fail() {
  echo "::error::$1"
  report "FAILED: $1"
  exit 1
}
# `set -e` can end the script anywhere: no end goes without a verdict.
verdict() {
  local command=${BASH_COMMAND%%$'\n'*}
  grep -qE '^(OPENED$|FAILED: )' "$out/result.txt" || (fail "stopped at: $command") || true
}
trap verdict EXIT

text=${PROOF_TEXT:?}
limit=${PROOF_LIMIT_SECONDS:?}
# The screen as text: WebView publishes the page to the accessibility tree.
dump() {
  adb shell uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 &&
    adb exec-out cat /sdcard/ui.xml >"$out/ui.xml"
}
drawn() { dump && grep -qF "$text" "$out/ui.xml"; }
# Counts from `$1`. Leaves in `missed` when the last look without the text began, or `$1` if none missed it.
wait_drawn() {
  local deadline=$(($1 + limit * 1000)) look
  missed=$1
  while look=$(now) && ! drawn; do
    missed=$look
    [ "$(now)" -lt "$deadline" ] || return 1
  done
  [ "$(now)" -le "$deadline" ]
}
# Prints the shape of the app in the page tree `$1`: 0 is portrait, 1 is landscape.
shape() {
  python3 - "$1" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET

for node in ET.parse(sys.argv[1]).iter("node"):
    if node.get("package") == "local.ads.shell":
        left, top, right, bottom = map(int, re.findall(r"\d+", node.get("bounds")))
        print(int(right - left > bottom - top))
        break
PY
}
# The capture can end well and leave an error message or part of a picture: the PNG is read to its end.
picture() {
  adb exec-out screencap -p >"$out/$1.png" && python3 - "$out/$1.png" <<'PY'
import struct
import sys
import zlib

data = open(sys.argv[1], "rb").read()
at, kind, pixels = 8, b"", b""
try:
    if data[:at] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("no PNG signature")
    while kind != b"IEND":
        size, kind = struct.unpack_from(">I4s", data, at)
        body = data[at + 8 : at + 8 + size]
        if struct.unpack_from(">I", data, at + 8 + size)[0] != zlib.crc32(kind + body):
            raise ValueError("damaged PNG")
        pixels += body if kind == b"IDAT" else b""
        at += 12 + size
    zlib.decompress(pixels)
except (ValueError, struct.error, zlib.error) as error:
    sys.exit(f"cannot read {sys.argv[1]}: {error}")
PY
}
# Where each text of the last dump sits, and the areas the system covers, in pixels.
layout() {
  report "layout $1: $(adb shell dumpsys window displays | tr -d '\r' |
    grep -oE 'type=(statusBars|navigationBars|displayCutout)[^]]*\]\[[0-9,]*\]' | sort -u | xargs)"
  # No pipe: `verdict` would name `tee`, the last command of it.
  python3 - "$out/ui.xml" >"$RUNNER_TEMP/layout.txt" <<'PY'
import sys
import xml.etree.ElementTree as ET

for node in ET.parse(sys.argv[1]).iter("node"):
    text = node.get("text") or node.get("content-desc")
    if text and node.get("package") == "local.ads.shell":
        print(" ", node.get("bounds"), text[:60])
PY
  tee -a "$out/result.txt" <"$RUNNER_TEMP/layout.txt"
}
# Locks the screen to a rotation and waits until the app has that shape: 0 is portrait, 1 is landscape.
turn() {
  local shape
  adb shell wm user-rotation lock "$1"
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    if drawn; then
      shape=$(shape "$out/ui.xml")
      [ "$shape" != "$1" ] || return 0
    fi
    sleep 1
  done
  adb shell dumpsys window displays | grep -iE 'rotation|orientation' | head -n 20 || true
  return 1
}
app_pid() { adb shell pidof "$app" | tr -d '\r' || true; }
same_process() { [ "$(app_pid)" = "$pid" ] || fail "the app closed by itself ($1)"; }
# Taps the centre of the first node whose text or description is exactly `$1`.
tap() {
  local bounds
  bounds=$(grep -oE "<node [^>]*(text|content-desc)=\"$1\"[^>]*>" "$out/ui.xml" | head -n 1 |
    sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/')
  [ -n "$bounds" ] || return 1
  # shellcheck disable=SC2086
  set -- $bounds
  local x=$((($1 + $3) / 2)) y=$((($2 + $4) / 2))
  adb exec-out screencap >"$RUNNER_TEMP/before.raw"
  # A touch of 80 ms: `input tap` lasts no time at all.
  adb shell input swipe $x $y $x $y 80
}

export ANDROID_AVD_HOME=${ANDROID_AVD_HOME:-$out/../avd}
mkdir -p "$ANDROID_AVD_HOME"
sdk=$ANDROID_HOME
# Every `adb` below talks only to the emulator started here, on a port no other one holds.
port=5554
while adb devices | grep -q "^emulator-$port[[:space:]]"; do
  port=$((port + 2))
  [ "$port" -le 5584 ] || fail "no free emulator port"
done
export ANDROID_SERIAL=emulator-$port
echo no | "$sdk/cmdline-tools/latest/bin/avdmanager" create avd -n proof -k "$image" -d pixel_7
"$sdk/emulator/emulator" -avd proof -port "$port" -no-window -no-audio -no-boot-anim -no-snapshot \
  -camera-back none -camera-front none -gpu swiftshader_indirect >"$out/emulator.log" 2>&1 &
finish() {
  verdict
  adb logcat -d >"$out/logcat.txt" 2>/dev/null || true
  adb emu kill >/dev/null 2>&1 || true
}
trap finish EXIT

boot=$(now)
timeout 300 adb wait-for-device || fail "the emulator did not start"
until [ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = 1 ]; do
  [ $(($(now) - boot)) -lt 300000 ] || fail "the emulator did not finish starting"
  sleep 1
done
report "emulator start: $(($(now) - boot)) ms"
adb shell settings put global hide_error_dialogs 1
adb shell wm user-rotation lock 0

report "package: $(stat -c %s "$apk") bytes"
adb install -r "$apk"
report "webview: $(adb shell dumpsys webviewupdate | tr -d '\r' | sed -n 's/^ *Current WebView package[^:]*: *//p')"

start=$(now)
adb shell am start -W -n "$app/.MainActivity" >"$out/am-start.txt"
cat "$out/am-start.txt"
wait_drawn "$start" || { picture not-drawn || true; fail "the interface text did not appear in $limit s"; }
report "start to drawn interface: between $((missed - start)) and $(($(now) - start)) ms ($(grep TotalTime "$out/am-start.txt" | tr -d '\r') ms to the first frame)"
upright=$(shape "$out/ui.xml")
[ "$upright" = 0 ] || fail "the interface did not show in portrait"
pid=$(app_pid)
[ -n "$pid" ] || fail "the app closed by itself (after drawing)"
sleep 2
picture portrait || fail "no picture in portrait"
layout portrait

turn 1 || { picture not-drawn-landscape || true; fail "the interface did not turn to landscape with its text"; }
picture landscape || fail "no picture in landscape"
layout landscape
same_process "landscape"

# Extra pictures of the menu and of the keyboard; they never decide the result.
# Bash turns `set -e` off inside `step || report`, so each step runs in a shell that stops at its first failure.
extra() {
  local status
  set +e
  (
    set -e
    "$@"
  )
  status=$?
  set -e
  [ "$status" = 0 ] || report "extra step not finished: $*"
}
turn 0 || report "portrait again: no"
# Touches `$1` and tells how much of the screen changed; the page tree can be too late to tell.
try_tap() {
  local changed
  if ! dump || ! tap "$1"; then
    report "touch on $1: not tried"
    return
  fi
  sleep 3
  picture "touch-$2"
  adb exec-out screencap >"$RUNNER_TEMP/after.raw"
  changed=$(python3 - "$RUNNER_TEMP/before.raw" "$RUNNER_TEMP/after.raw" <<'PY'
import sys

before, after = (open(path, "rb").read()[16:] for path in sys.argv[1:])
pixels = len(after) // 4
if not pixels or len(before) != len(after):
    sys.exit("no two pictures of the same size to compare")
print(100 * sum(before[i : i + 4] != after[i : i + 4] for i in range(0, 4 * pixels, 4)) // pixels)
PY
  )
  report "touch on $1: $changed% of the screen changed"
}
touch_terminal() {
  local width height
  read -r width height < <(adb shell wm size | tr -d '\r' | sed -E 's/.* ([0-9]+)x([0-9]+)/\1 \2/')
  adb shell input tap $((width / 2)) $((height * 7 / 10))
  sleep 3
  picture touch-terminal
  report "keyboard after touching the terminal: $(adb shell dumpsys input_method | tr -d '\r' | grep -o 'mInputShown=[a-z]*' | sort -u | xargs)"
}
extra try_tap Menu menu
extra try_tap "Usage and accounts" usage
extra touch_terminal

same_process "end of the run"
report "OPENED"
