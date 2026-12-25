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
side() { sips -g "$1" "$2" | awk 'END { print $2 }'; }
# The screenshot keeps the panel upright: a landscape picture is turned until its text reads.
upright() {
  local turn
  for turn in 0 90 270; do
    sips -r "$turn" "$1" --out "$2" >/dev/null
    "$work/find-text" "$text" "$2" >/dev/null && return
  done
  return 1
}
layout() {
  report "layout $1:"
  "$work/find-text" --layout "$out/$1.png" | tee -a "$out/result.txt"
}
# Starts the app, takes a picture `$1` and leaves the time to the first one with the text in `drawn_ms`.
open_and_wait() {
  local name=$1 start deadline frames="$work/$1" found="" at
  mkdir -p "$frames"
  start=$(now)
  pid=$(xcrun simctl launch "$device" "$app" | awk '{ print $NF }')
  deadline=$((SECONDS + limit))
  # Pictures first, reading later: reading one takes longer than taking it.
  while [ -z "$found" ] && [ "$SECONDS" -lt "$deadline" ]; do
    local batch=()
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      at=$(printf '%06d' $(($(now) - start)))
      shot "$frames/$at.png" && batch+=("$frames/$at.png")
    done
    [ ${#batch[@]} -gt 0 ] || continue
    found=$("$work/find-text" "$text" "${batch[@]}" || true)
  done
  sleep 2
  shot "$work/$name.png"
  if [ -z "$found" ]; then
    cp "$work/$name.png" "$out/not-drawn-$name.png"
    fail "the interface text did not appear in $limit s ($name)"
  fi
  drawn_ms=$((10#$(basename "$found" .png)))
  kill -0 "$pid" 2>/dev/null || fail "the app closed by itself ($name)"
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
open_and_wait portrait
report "start to drawn interface: at most $drawn_ms ms (portrait, first start)"
cp "$work/portrait.png" "$out/portrait.png"
layout portrait
sleep 5
kill -0 "$pid" 2>/dev/null || fail "the app closed by itself (portrait)"

# `simctl` cannot turn the device: a copy of the same build that only allows landscape shows that layout.
xcrun simctl terminate "$device" "$app"
turned="$work/landscape.app"
ditto "$bundle" "$turned"
plutil -replace UISupportedInterfaceOrientations -json '["UIInterfaceOrientationLandscapeRight"]' "$turned/Info.plist"
codesign --force --sign - "$turned"
xcrun simctl install "$device" "$turned"
open_and_wait landscape
report "start to drawn interface: at most $drawn_ms ms (landscape, second start)"
upright "$work/landscape.png" "$out/landscape.png" || fail "the landscape text did not read"
[ "$(side pixelWidth "$out/landscape.png")" -gt "$(side pixelHeight "$out/landscape.png")" ] ||
  fail "the app did not turn to landscape"
layout landscape
kill -0 "$pid" 2>/dev/null || fail "the app closed by itself (end of the run)"
report "OPENED"
