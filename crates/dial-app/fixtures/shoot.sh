#!/usr/bin/env bash
# Photographs every screen of a Dial.app running on fake-dial's made-up data.
#   shoot.sh <Dial binary> <output folder>
# macOS only. Needs screen recording and accessibility permission for the shell.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bin="$1"
out="$2"
mkdir -p "$out"

app="$(mktemp -d)/Dial.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/Dial"
cp "$here/fake-dial" "$app/Contents/Helpers/dial"
cp "$here/../../../macos/Resources/Dial.icns" "$app/Contents/Resources/" 2>/dev/null
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Dial</string>
  <key>CFBundleIdentifier</key><string>io.github.medpar.dial.shots</string>
  <key>CFBundleExecutable</key><string>Dial</string>
  <key>CFBundleIconFile</key><string>Dial</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --deep --sign - "$app" 2>/dev/null

pid=""
launch() { # env assignments…
  env "$@" "$app/Contents/MacOS/Dial" >>"$out/app.log" 2>&1 &
  pid=$!
  sleep "${WAIT:-6}"
}
quit() {
  kill "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
  if [ "$(uname)" = Darwin ]; then defaults delete io.github.medpar.dial.shots 2>/dev/null; fi
}
shot() {
  sleep "${2:-1}"
  if ! kill -0 "$pid" 2>/dev/null; then echo "✗ $1: the app is gone" | tee -a "$out/failed.txt"; return; fi
  screencapture -x "$out/$1.png"
  echo "✓ $1"
}
keys() { osascript -e "tell application \"System Events\" to $1" 2>>"$out/keys.log"; }
key() { keys "keystroke \"$1\" using command down"; }
code() { keys "key code $1"; }   # 125 down, 126 up, 36 return, 53 escape
menu() { keys "tell (first process whose unix id is $pid) to $1"; }
dark() { osascript -e "tell application \"System Events\" to tell appearance preferences to set dark mode to $1" 2>>"$out/keys.log"; sleep 2; }

for mode in light dark; do
  [ "$mode" = dark ] && dark true || dark false

  launch DIAL_OPEN_ON_LAUNCH=1
  shot "$mode-popover-claude" 1
  code 125; code 125; shot "$mode-popover-selected"
  key 2; shot "$mode-popover-codex"
  key 3; shot "$mode-popover-antigravity"
  key 1; key f; sleep 1; keys 'keystroke "side"'; shot "$mode-popover-search"
  quit

  launch DIAL_OPEN_MANAGER=1
  shot "$mode-account"
  menu 'set position of window 1 to {60, 60}'
  menu 'set size of window 1 to {900, 860}'
  shot "$mode-account-tall"
  if [ "$mode" = light ]; then
    code 125; shot account-high
    code 125; shot account-paused
    code 125; shot account-expired
    code 125; code 125; code 125; shot account-antigravity
    code 125; shot server 2
    code 125; shot server-missing 2
  fi
  key ","; shot "$mode-settings-general" 2
  quit

  launch DIAL_OPEN_MANAGER=activity
  shot "$mode-activity"
  quit

  WAIT=8 launch DIAL_OPEN_MANAGER=tokens
  menu 'set position of window 1 to {60, 30}'
  menu 'set size of window 1 to {900, 980}'
  shot "$mode-tokens-1" 2
  for n in 2 3 4 5; do
    swift - 2>/dev/null <<'SWIFT' || true
import CoreGraphics
import Foundation
CGWarpMouseCursorPosition(CGPoint(x: 600, y: 500))
for _ in 0..<9 {
    CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: -100, wheel2: 0, wheel3: 0)?.post(tap: .cghidEventTap)
    usleep(30_000)
}
SWIFT
    shot "$mode-tokens-$n" 1
  done
  quit
done
dark false

# Sheets: signing in from the popover opens the window with the task sheet.
launch DIAL_OPEN_ON_LAUNCH=1
key n; shot sheet-task 3
quit

ls "$out"
