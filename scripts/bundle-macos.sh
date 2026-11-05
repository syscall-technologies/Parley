#!/bin/sh
# Wraps the parley binary into target/<profile>/Parley.app so macOS features
# that need a bundle (notifications, dock identity) work. Usage:
#   scripts/bundle-macos.sh [debug|release]   (default: debug; builds first)
set -eu
profile="${1:-debug}"
flag=""; [ "$profile" = release ] && flag="--release"
cargo build -q -p parley $flag
root="target/$profile/Parley.app"
rm -rf "$root"
mkdir -p "$root/Contents/MacOS" "$root/Contents/Resources"
cp "target/$profile/parley" "$root/Contents/MacOS/parley"
cp app/assets/Parley.icns "$root/Contents/Resources/Parley.icns"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat > "$root/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>rs.parley.app</string>
  <key>CFBundleName</key><string>Parley</string>
  <key>CFBundleDisplayName</key><string>Parley</string>
  <key>CFBundleExecutable</key><string>parley</string>
  <key>CFBundleIconFile</key><string>Parley</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Parley uses your microphone in calls and meetings.</string>
  <key>NSCameraUsageDescription</key><string>Parley uses your camera in calls and meetings when you turn it on.</string>
</dict>
</plist>
PLIST
# Ad-hoc sign the whole bundle (seals Info.plist; enough for local use).
codesign --force --sign - "$root"
echo "$root"
