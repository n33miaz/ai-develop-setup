#!/usr/bin/env bash
# Opens the simulator build and fails unless the interface draws `PROOF_TEXT`.
# usage: ios.sh <app folder> <output folder>
set -euo pipefail

bundle=$1 out=$2
app=local.ads.shell
text=${PROOF_TEXT:?}
limit=${PROOF_LIMIT_SECONDS:?}
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
mkdir -p "$out"

now() { python3 -c 'import time; print(int(time.time() * 1000))'; }
report() { echo "$1" | tee -a "$out/result.txt"; }
fail() {
  echo "::error::$1"
  report "FAILED: $1"
  exit 1
}
shot() { xcrun simctl io "$device" screenshot "$1" >/dev/null 2>&1; }
layout() {
  report "layout $1:"
  "$work/find-text" --layout "$out/$1.png" | tee -a "$out/result.txt"
}
# Waits until the text shows with the shape `$1`, portrait or landscape, counting from `$2`. Leaves the picture,
# upright, in `$1.png` and the time in `drawn`. A panel of a landscape app may come sideways in the screenshot.
wait_drawn() {
  local shape=$1 start=$2 deadline=$((SECONDS + $3)) frames found="" turned frame before="" at
  frames=$(mktemp -d "$work/$shape.XXXX")
  # Pictures first, reading later: reading one takes longer than taking it.
  while [ -z "$found" ] && [ "$SECONDS" -lt "$deadline" ]; do
    local batch=()
    for _ in 1 2 3 4 5; do
      at=$(printf '%06d' $(($(now) - start)))
      shot "$frames/$at.png" && batch+=("$frames/$at.png")
    done
    [ ${#batch[@]} -gt 0 ] || continue
    found=$("$work/find-text" "$text" "$shape" "${batch[@]}" 2>/dev/null || true)
  done
  if [ -z "$found" ]; then
    shot "$out/not-drawn-$shape.png"
    layout "not-drawn-$shape"
    kill -0 "$pid" 2>/dev/null || report "the app closed by itself"
    return 1
  fi
  read -r found turned <<<"$found"
  for frame in "$frames"/*.png; do
    [ "$frame" != "$found" ] || break
    before=$(basename "$frame" .png)
  done
  drawn="between $((10#${before:-0})) and $((10#$(basename "$found" .png))) ms"
  sleep 2
  shot "$work/$shape.png"
  sips -r "$turned" "$work/$shape.png" --out "$out/$shape.png" >/dev/null
  layout "$shape"
}
launch() { pid=$(xcrun simctl launch "$device" "$app" | awk '{ print $NF }'); }
# Turns the device with the menu of the Simulator, which needs a window and permission to drive it.
rotate() {
  open -a Simulator --args -CurrentDeviceUDID "$device"
  sleep 15
  perl -e 'alarm 60; exec @ARGV' osascript -e 'tell application "Simulator" to activate' -e 'delay 2' \
    -e 'tell application "System Events" to tell process "Simulator" to click menu item "Rotate Left" of menu "Device" of menu bar 1'
}

swiftc -O "$here/find-text.swift" -o "$work/find-text"

read -r device model < <(xcrun simctl list devices available -j | python3 -c '
import json, re, sys
found = []
for runtime, devices in json.load(sys.stdin)["devices"].items():
    version = re.search(r"iOS-(\d+)-(\d+)", runtime)
    for device in devices:
        model = re.fullmatch(r"iPhone (\d+)", device["name"])
        if version and model:
            key = (int(version[1]), int(version[2]), int(model[1]))
            found.append((key, device["udid"], device["name"]))
if found:
    (major, minor, _), udid, name = max(found)
    print(udid, f"{name}, iOS {major}.{minor}")
') || fail "no iPhone simulator"
finish() {
  xcrun simctl spawn "$device" log show --last 10m --style compact \
    --predicate 'process == "ads-shell"' >"$out/app.log" 2>/dev/null || true
  xcrun simctl shutdown "$device" >/dev/null 2>&1 || true
}
trap finish EXIT
boot=$(now)
xcrun simctl boot "$device"
xcrun simctl bootstatus "$device" -b >/dev/null
report "simulator: $model"
report "simulator start: $(($(now) - boot)) ms"

ditto -c -k --keepParent "$bundle" "$work/app.zip"
report "package: $(($(du -sk "$bundle" | cut -f 1) * 1024)) bytes, $(stat -f %z "$work/app.zip") bytes zipped"

xcrun simctl install "$device" "$bundle"
start=$(now)
launch
wait_drawn portrait "$start" "$limit" || fail "the interface text did not appear in $limit s"
report "start to drawn interface: $drawn"
sleep 5
kill -0 "$pid" 2>/dev/null || fail "the app closed by itself (portrait)"

if rotate && wait_drawn landscape "$(now)" 60; then
  report "landscape: the device turned with the app open"
else
  # A copy of the same build that only allows landscape shows that layout.
  xcrun simctl terminate "$device" "$app" || true
  turned="$work/landscape.app"
  ditto "$bundle" "$turned"
  plutil -replace UISupportedInterfaceOrientations -json '["UIInterfaceOrientationLandscapeRight"]' "$turned/Info.plist"
  codesign --force --sign - "$turned"
  xcrun simctl install "$device" "$turned"
  start=$(now)
  launch
  if ! wait_drawn landscape "$start" "$limit"; then
    xcrun simctl spawn "$device" log show --last 3m --style compact \
      --predicate 'process == "ads-shell"' 2>/dev/null | grep -iE 'orientation|exception|error|fault' | head -n 40 || true
    fail "the interface text did not appear in landscape"
  fi
  report "landscape: a copy that only allows it, $drawn"
fi
kill -0 "$pid" 2>/dev/null || fail "the app closed by itself (end of the run)"
report "OPENED"
