#!/bin/sh
# Wraps the msteams binary into target/<profile>/msteams.app so macOS features
# that need a bundle (notifications, dock identity) work. Usage:
#   scripts/bundle-macos.sh [debug|release]   (default: debug; builds first)
set -eu
profile="${1:-debug}"
flag=""; [ "$profile" = release ] && flag="--release"
cargo build -q -p msteams $flag
root="target/$profile/msteams.app"
rm -rf "$root"
mkdir -p "$root/Contents/MacOS"
cp "target/$profile/msteams" "$root/Contents/MacOS/msteams"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat > "$root/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>dev.msteams-rework.app</string>
  <key>CFBundleName</key><string>msteams</string>
  <key>CFBundleDisplayName</key><string>msteams</string>
  <key>CFBundleExecutable</key><string>msteams</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Calls and meetings use your microphone.</string>
  <key>NSCameraUsageDescription</key><string>Calls and meetings use your camera when you turn it on.</string>
</dict>
</plist>
PLIST
# Ad-hoc sign the whole bundle (seals Info.plist; enough for local use).
codesign --force --sign - "$root"
echo "$root"
