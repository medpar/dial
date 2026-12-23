#!/usr/bin/env bash
# roll.sh <Dial binary> <output folder>: records figures that change (temporary)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"; mkdir -p "$2"
sed '/^for mode in light dark/,$d' "$here/shoot.sh" > "$here/roll-setup.sh"
. "$here/roll-setup.sh"
export DIAL_GROW="$(mktemp)"
WAIT=6 launch DIAL_OPEN_MANAGER=tokens
menu 'set position of window 1 to {60, 60}'
menu 'set size of window 1 to {900, 700}'
screencapture -v -V 40 -x "$out/roll.mov" & rec=$!
sleep 1; shot roll-a; wait $rec
shot roll-b
wc -c "$DIAL_GROW"; ls -l "$out"
quit
