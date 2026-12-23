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
add Serv; sleep 6; shot sheet; tap 700 86 move; sleep 1; code 53; sleep 1
for x in 168 317 370; do tap $x 106 move; shot hover-$x 1.5; done
quit
export DIAL_GROW="$(mktemp)"
WAIT=6 launch DIAL_OPEN_MANAGER=tokens
menu 'set position of window 1 to {60, 60}'
menu 'set size of window 1 to {900, 700}'
screencapture -v -V 45 -x "$out/roll.mov" & rec=$!
wait $rec
quit
