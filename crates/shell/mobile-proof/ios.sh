#!/usr/bin/env bash
# Opens the simulator build and fails unless the interface draws `PROOF_TEXT`.
# usage: ios.sh <app folder> <output folder>
set -euo pipefail

bundle=$1 out=$2
app=local.ads.shell
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
mkdir -p "$out"
: >"$out/result.txt"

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
# Leaves the time in `ms`: printed for a `$( ... )`, a failed reading would not end the script.
now() {
  if ! ms=$(python3 -c 'import time; print(int(time.monotonic() * 1000))') || [ -z "$ms" ]; then
    fail "the clock of the proof gave no time"
  fi
}

text=${PROOF_TEXT:?}
limit=${PROOF_LIMIT_SECONDS:?}
shot() { xcrun simctl io "$device" screenshot "$1" >/dev/null 2>&1; }
layout() {
  report "layout $1:"
  "$work/find-text" --layout "$out/$1.png" | tee -a "$out/result.txt"
}
# Waits until the text shows with the shape `$1`, portrait or landscape, counting from `$2`. Leaves the picture,
# upright, in `$1.png` and the time in `drawn`. The screenshot of a turned device comes sideways.
wait_drawn() {
  local shape=$1 start=$2 frames found="" turned frame before="" at="" took status=0
  frames=$(mktemp -d "$work/$shape.XXXX")
  # Pictures first, reading later: reading one takes longer than taking it.
  # The first look always happens, even when the launch took the whole limit.
  while [ -z "$found" ] && { [ -z "$at" ] || { now; [ $((ms - start)) -lt $(($3 * 1000)) ]; }; }; do
    local batch=()
    for _ in 1 2 3 4 5; do
      now
      at=$(printf '%06d' $((ms - start)))
      shot "$frames/$at.png" || continue
      # Named `<asked>_<taken>`: the screen showed some time between the two.
      now
      frame=$frames/${at}_$(printf '%06d' $((ms - start))).png
      mv "$frames/$at.png" "$frame"
      batch+=("$frame")
    done
    [ ${#batch[@]} -gt 0 ] || continue
    status=0
    found=$("$work/find-text" "$text" "$shape" "${batch[@]}") || status=$?
    if [ -n "$found" ]; then
      took=${found%.png *}
      # The first picture with the text came too late, so every later one did.
      [ $((10#${took##*_})) -le $(($3 * 1000)) ] || { found=""; break; }
    fi
  done
  if [ -z "$found" ]; then
    # 1 is the answer "no picture has the text".
    [ "$status" -le 1 ] || report "the reader of the pictures failed ($status)"
    shot "$out/not-drawn-$shape.png"
    layout "not-drawn-$shape"
    kill -0 "$pid" 2>/dev/null || report "the app closed by itself"
    return 1
  fi
  read -r found turned <<<"$found"
  for frame in "$frames"/*_*.png; do
    [ "$frame" != "$found" ] || break
    before=$(basename "$frame" .png)
  done
  before=${before%_*} took=$(basename "$found" .png)
  drawn="between $((10#${before:-0})) and $((10#${took##*_})) ms"
  sleep 2
  # `wait_drawn ... || fail` turns `set -e` off in here.
  # The picture kept is a new one, so it is read again.
  if ! { shot "$work/$shape.png" &&
    found=$("$work/find-text" "$text" "$shape" "$work/$shape.png") &&
    turned=${found##* } &&
    sips -r "$turned" "$work/$shape.png" --out "$out/$shape.png" >/dev/null &&
    layout "$shape"; }; then
    report "no picture in $shape"
    return 1
  fi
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
booted=""
finish() {
  verdict
  xcrun simctl spawn "$device" log show --last 10m --style compact \
    --predicate 'process == "ads-shell"' >"$out/app.log" 2>/dev/null || true
  # A simulator that refused to boot may be in use by someone else.
  [ -z "$booted" ] || xcrun simctl shutdown "$device" >/dev/null 2>&1 || true
}
trap finish EXIT
now
boot=$ms
xcrun simctl boot "$device"
booted=1
xcrun simctl bootstatus "$device" -b >/dev/null
report "simulator: $model"
now
report "simulator start: $((ms - boot)) ms"

ditto -c -k --keepParent "$bundle" "$work/app.zip"
report "package: $(($(du -sk "$bundle" | cut -f 1) * 1024)) bytes, $(stat -f %z "$work/app.zip") bytes zipped"

xcrun simctl install "$device" "$bundle"
now
start=$ms
launch
wait_drawn portrait "$start" "$limit" || fail "the interface text or its picture did not appear in $limit s"
report "start to drawn interface: $drawn"
sleep 5
kill -0 "$pid" 2>/dev/null || fail "the app closed by itself (portrait)"

rotate >/dev/null || fail "the simulator did not turn"
now
wait_drawn landscape "$ms" "$limit" || fail "the interface text or its picture did not appear in landscape"
kill -0 "$pid" 2>/dev/null || fail "the app closed by itself (end of the run)"
report "OPENED"
