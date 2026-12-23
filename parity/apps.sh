#!/bin/bash
# apps.sh DIR: builds the stand-in apps into DIR.
set -euo pipefail
cd "$(dirname "$0")"; mkdir -p "$1"
clang -fobjc-arc -framework Cocoa fakeapp.m -o "$1/fake"
while read -r app exe id; do
  c="$1/$app.app/Contents"; mkdir -p "$c/MacOS"; cp "$1/fake" "$c/MacOS/$exe"
  cat > "$c/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>$id</string><key>CFBundleExecutable</key><string>$exe</string><key>CFBundleName</key><string>$app</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleShortVersionString</key><string>1.0</string><key>CFBundleVersion</key><string>1</string></dict></plist>
P
  codesign --force --sign - "$1/$app.app"
done <<L
Claude Claude com.anthropic.claudefordesktop
ChatGPT ChatGPT com.openai.codex
Antigravity Antigravity com.google.antigravity
L
