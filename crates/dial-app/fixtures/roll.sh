#!/usr/bin/env bash
# roll.sh <Dial binary> <output folder>: records figures that change (temporary)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"; mkdir -p "$2"
sed '/^for mode in light dark/,$d' "$here/shoot.sh" > "$here/roll-setup.sh"
. "$here/roll-setup.sh"
add() { tap 370 86; sleep 1.5; keys "keystroke \"$1\""; sleep 0.5; code 36; sleep 1.5; }
# What the toolbar is made of
clang -fobjc-arc -dynamiclib -arch arm64 -framework Cocoa "$here/dump.m" -o "$out/dump.dylib"
export DIAL_DUMP="$out/dump.txt"
launch DYLD_INSERT_LIBRARIES="$out/dump.dylib" DIAL_OPEN_MANAGER=1
menu 'set position of window 1 to {60, 60}'; menu 'set size of window 1 to {900, 860}'; sleep 3
tap 370 86; shot add-open 1.8; code 53; sleep 1
tap 370 86; shot add-again 1.8; code 53; sleep 1
quit
