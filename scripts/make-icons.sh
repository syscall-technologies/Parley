#!/bin/sh
# Renders app/assets/parley-icon.svg into app/assets/Parley.icns (every size, @1x and @2x).
# Needs rsvg-convert (brew install librsvg) and iconutil; the .icns is committed, so only
# rerun this after editing the artwork (docs/assets.md).
set -eu
set=target/Parley.iconset
rm -rf "$set"
mkdir -p "$set"
for size in 16 32 128 256 512; do
  rsvg-convert -w $size -h $size app/assets/parley-icon.svg -o "$set/icon_${size}x${size}.png"
  rsvg-convert -w $((size * 2)) -h $((size * 2)) app/assets/parley-icon.svg -o "$set/icon_${size}x${size}@2x.png"
done
iconutil -c icns -o app/assets/Parley.icns "$set"
echo app/assets/Parley.icns
