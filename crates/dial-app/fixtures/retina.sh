#!/usr/bin/env bash
# Puts a Retina screen on a machine that has none, until it is shut down.
#   retina.sh <folder for its log>
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$1"
tool="$(mktemp -d)/display"
clang -fobjc-arc -framework Cocoa "$here/display.m" -o "$tool" || exit 0
nohup "$tool" 1440 900 >"$1/display.log" 2>&1 &
sleep 8
cat "$1/display.log"
if [ -f "$here/probe.swift" ]; then
  swiftc "$here/probe.swift" -Xlinker -platform_version -Xlinker macos -Xlinker 14.0 -Xlinker 14.0 -o "$tool-probe" && "$tool-probe" "$1/probe.png" >"$1/probe.txt" 2>&1
fi
exit 0
