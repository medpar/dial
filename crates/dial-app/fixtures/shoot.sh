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
cp "$here/../resources/Dial.icns" "$app/Contents/Resources/" 2>/dev/null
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

# The pointer, for what accessibility can't reach.
clang -framework ApplicationServices "$here/tap.c" -o "$app/../tap"
tap() { "$app/../tap" "$@"; }

pid=""
launch() { # env assignments…
  env "$@" "$app/Contents/MacOS/Dial" >>"$out/app.log" 2>&1 &
  pid=$!
  sleep "${WAIT:-6}"
}
quit() {
  echo "$(ps -o rss= -p "$pid") KB" >>"$out/memory.txt"
  kill "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
  if [ "$(uname)" = Darwin ]; then defaults delete io.github.medpar.dial.shots 2>/dev/null; fi
}
shot() {
  sleep "${2:-1}"
  if ! kill -0 "$pid" 2>/dev/null; then echo "✗ $1: the app is gone" | tee -a "$out/failed.txt"; return; fi
  screencapture -x -m "$out/$1.png"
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

  # Every tag color.
  launch DIAL_ALL_TAGS=1 DIAL_OPEN_MANAGER=1; shot "$mode-tags-window"; quit
  launch DIAL_ALL_TAGS=1 DIAL_OPEN_ON_LAUNCH=1; shot "$mode-tags-claude"; key 2; shot "$mode-tags-codex"; quit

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
    tap 600 500 wheel
    shot "$mode-tokens-$n" 1
  done
  quit
done
dark false

launch DIAL_OPEN_ON_LAUNCH=1
key n; shot sheet-task 5
quit

# Sheets, through the toolbar's Add menu.
launch DIAL_OPEN_MANAGER=1
menu 'set position of window 1 to {60, 60}'
tap 370 86; shot menu-add 1.5; code 53; sleep 1
add() { # what to type to find the item
  tap 370 86; sleep 1.5; keys "keystroke \"$1\""; sleep 0.5; code 36; sleep 1.5
}
add Serv; shot sheet-server; code 53; sleep 1
tap 920 158; shot page-menu 1.5; code 53; sleep 1
tap 153 180 right; shot sidebar-menu 1.5; code 53; sleep 1
tap 920 158; sleep 1; keys 'keystroke "Edit"'; sleep 0.5; code 36; shot sheet-edit 2; code 53; sleep 1
add Codex; shot sheet-account; code 53; sleep 1
add Claude; shot sheet-account-2; code 36; shot sheet-task-2 3; code 53; sleep 1
key ","; sleep 1
for n in 2 3; do
  menu "click button $n of toolbar 1 of window 1"; shot "settings-$n" 1.5
done
quit

launch DIAL_OPEN_ON_LAUNCH=1
tap 1390 60; shot popover-menu 1.5; code 53
quit
launch DIAL_OPEN_ON_LAUNCH=1
tap 1377 163; shot popover-account-menu 1.5; code 53
quit
launch DIAL_OPEN_ON_LAUNCH=1
tap 1100 290 move; shot popover-hover 1
tap 1100 290 right; shot popover-context 1.5; code 53
quit
launch DIAL_OPEN_ON_LAUNCH=1
tap 1242 60; shot popover-compact
quit
defaults write io.github.medpar.dial.shots compactMode -bool true
launch DIAL_OPEN_ON_LAUNCH=1
shot popover-compact-2
quit

dark true
launch DIAL_OPEN_MANAGER=1
menu 'set position of window 1 to {60, 60}'
add Serv; shot dark-sheet-server; code 53; sleep 1
quit
dark false

tokens() {
  WAIT=8 launch DIAL_OPEN_MANAGER=tokens
  menu 'set frontmost to true'
  menu 'set position of window 1 to {60, 30}'
  menu 'set size of window 1 to {900, 980}'
  sleep 1
}
wheel() { for _ in $(seq "$1"); do tap 600 500 wheel; sleep 1; done; }
pick() { sleep 1; keys "keystroke \"$1\""; sleep 0.5; code 36; sleep 1; } # from an open menu

tokens
tap 600 500 wheel 3; sleep 1
tap 700 600 move; shot tokens-tip-1 1
tap 600 500 wheel 6; sleep 1
tap 700 822 move; shot tokens-tip-2 1
wheel 1; tap 800 120 move; shot tokens-tip-3 1
tap 909 302; shot sheet-plan 2; code 53; sleep 1
wheel 2; tap 893 557; shot sheet-connect 2; code 53
quit

tokens
tap 600 500 wheel 3; sleep 1
tap 847 469; shot tokens-by-menu; pick "By acc"; shot tokens-by-account
tap 600 500 wheel 6; sleep 1
quit

# The groups name accounts, which can be renamed from here.
tokens
tap 600 500 wheel 9; sleep 1
tap 400 220 right; shot tokens-row-menu 1.5
code 53
quit

# What explains the toolbar's buttons.
launch DIAL_OPEN_MANAGER=1
menu 'set frontmost to true'
menu 'set position of window 1 to {60, 60}'
tip() { tap 700 500 move; sleep 1; tap "$1" 86 move; shot "$2" 3; }
tip 168 tip-sidebar
tip 317 tip-refresh
tip 370 tip-add
tap 168 86; sleep 1.5; tip 168 tip-sidebar-hidden
quit

# What just happened, at the bottom.
launch DIAL_OPEN_MANAGER=1
menu 'set frontmost to true'
menu 'set position of window 1 to {60, 60}'
tap 920 158; pick "Close"; shot toast 0.3
quit

# Pages in windows of all sizes, without and with the sidebar.
launch DIAL_OPEN_MANAGER=1
menu 'set frontmost to true'
menu 'set position of window 1 to {20, 30}'
tap 128 56; sleep 1.5; tap 700 700 move
for w in 720 800 1000 1200 1380; do
  menu "set size of window 1 to {$w, 700}"; shot "wide-$w" 1
done
tap 128 56; sleep 1.5; tap 700 700 move; shot wide-sidebar 1
quit

dark true
tokens
tap 600 500 wheel 4; shot dark-tokens-rest 1.5
quit
dark false

# A scroll with the pointer over a chart, and the tooltip once it rests.
tokens
tap 600 500 wheel 4; shot tokens-rest 1.5
quit

ls "$out"
