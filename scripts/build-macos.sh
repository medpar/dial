#!/usr/bin/env bash
# Builds dist/Dial.app (menu bar + manager app with the dial CLI inside),
# standalone dist/dial-<os>-<arch> binaries, dist/Dial-macos.zip and
# dist/SHA256SUMS. Linux binaries need cargo-zigbuild, or can be put into
# dist/ beforehand; without either they are left out.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${VERSION:-$(git describe --tags --always --dirty 2>/dev/null | sed 's/^v//' || echo 2.0.0)}"
export DIAL_VERSION="$VERSION" MACOSX_DEPLOYMENT_TARGET=14.0
mkdir -p dist

arm=aarch64-apple-darwin
intel=x86_64-apple-darwin
rustup target add "$arm" "$intel" >/dev/null 2>&1 || true

echo "→ dial CLI and app ${VERSION}"
for target in "$arm" "$intel"; do
  cargo build --release --locked --target "$target" -p dial -p dial-app
done
cp "target/$arm/release/dial" dist/dial-darwin-arm64
cp "target/$intel/release/dial" dist/dial-darwin-amd64
lipo -create -output dist/dial-darwin-universal dist/dial-darwin-arm64 dist/dial-darwin-amd64

if command -v cargo-zigbuild >/dev/null 2>&1; then
  for pair in amd64:x86_64 arm64:aarch64; do
    target="${pair#*:}-unknown-linux-musl"
    rustup target add "$target" >/dev/null 2>&1 || true
    cargo zigbuild --release --locked --target "$target" -p dial
    cp "target/$target/release/dial" "dist/dial-linux-${pair%%:*}"
  done
fi

APP=dist/Dial.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Helpers"
lipo -create -output "$APP/Contents/MacOS/Dial" "target/$arm/release/dial-app" "target/$intel/release/dial-app"
cp dist/dial-darwin-universal "$APP/Contents/Helpers/dial"
cp crates/dial-app/resources/Dial.icns "$APP/Contents/Resources/Dial.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Dial</string>
  <key>CFBundleDisplayName</key><string>Dial</string>
  <key>CFBundleIdentifier</key><string>io.github.medpar.dial</string>
  <key>CFBundleExecutable</key><string>Dial</string>
  <key>CFBundleIconFile</key><string>Dial</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION%%-*}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>MIT License</string>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP" >/dev/null 2>&1
(
  cd dist
  rm -f Dial-macos.zip SHA256SUMS
  ditto -c -k --keepParent Dial.app Dial-macos.zip
  shasum -a 256 Dial-macos.zip dial-darwin-* $(ls dial-linux-* 2>/dev/null) > SHA256SUMS
)
echo "✓ dist/Dial.app ($(du -sh "$APP" | cut -f1)): $(cd dist && ls Dial-macos.zip dial-* SHA256SUMS | tr '\n' ' ')"
