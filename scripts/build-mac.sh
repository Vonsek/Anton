#!/bin/bash
# Called only by the manual Mac build. No project data or credentials are inputs.
set -euo pipefail
cd "$(dirname "$0")/.."
dest="${RUNNER_TEMP:?}/Anton-${GITHUB_RUN_ID:?}-${GITHUB_RUN_ATTEMPT:?}"
mkdir "$dest"
app="$dest/Anton.app"
res="$app/Contents/Resources"
mkdir -p "$app/Contents/MacOS" "$res"
for arch in arm64 x86_64; do
  swift build --package-path macOS -c release --arch "$arch" --product AntonMac
  path="$(swift build --package-path macOS -c release --arch "$arch" --show-bin-path)"
  cp "$path/AntonMac" "$dest/$arch"
done
bin="$app/Contents/MacOS/Anton"
lipo -create "$dest/arm64" "$dest/x86_64" -output "$bin"
lipo "$bin" -verify_arch arm64 x86_64
cp macOS/Info.plist "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "${GITHUB_RUN_NUMBER:?}" "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp assets/glod-poster.png assets/glod.png "$res/"
cp assets/fonts/instrumentserif.ttf "$res/InstrumentSerif.ttf"
cp assets/fonts/instrumentserif-OFL.txt "$res/"
cp locales/translations.json "$res/"
mkdir "$dest/Anton.iconset"
icon="ios/App/Resources/Assets.xcassets/AppIcon.appiconset/AppIcon.png"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$icon" --out "$dest/Anton.iconset/icon_${size}x${size}.png" >/dev/null
  sips -z "$((size*2))" "$((size*2))" "$icon" --out "$dest/Anton.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$dest/Anton.iconset" -o "$res/Anton.icns"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict --verbose=2 "$app"
mkdir -p dist
zip="Anton-macOS-universal.zip"
ditto -c -k --norsrc --noextattr --keepParent "$app" "dist/$zip"
python3 scripts/mac_bundle.py "dist/$zip"
(cd dist && shasum -a 256 "$zip" > "$zip.sha256" && shasum -a 256 -c "$zip.sha256")
