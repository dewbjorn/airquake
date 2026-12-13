#!/bin/bash
# Builds Airquake.app for Intel and Apple silicon Macs in one universal binary.
# Needs rustup with the x86_64-apple-darwin and aarch64-apple-darwin targets, and Xcode's
# command line tools for lipo, iconutil and codesign.
set -euo pipefail

cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=target/macos
app="$out/Airquake.app"
# Big Sur is the first macOS for Apple silicon
export MACOSX_DEPLOYMENT_TARGET=11.0

for target in x86_64-apple-darwin aarch64-apple-darwin; do
    cargo build --release --locked --target "$target"
done

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/airquake" \
    target/x86_64-apple-darwin/release/airquake \
    target/aarch64-apple-darwin/release/airquake

iconset="$out/airquake.iconset"
rm -rf "$iconset"
mkdir -p "$iconset"
# the source is 256px, so the 512px sizes would only be blurry upscales
for size in 16 32 128 256; do
    sips -z "$size" "$size" assets/airquake.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    if [ "$double" -le 256 ]; then
        sips -z "$double" "$double" assets/airquake.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
    fi
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/airquake.icns"
rm -rf "$iconset"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>Airquake</string>
    <key>CFBundleExecutable</key>
    <string>airquake</string>
    <key>CFBundleIconFile</key>
    <string>airquake</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.dewbjorn.airquake</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Airquake</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist" >/dev/null

# ad-hoc: runs on the machine that built it and on others after the quarantine flag is
# cleared. macOS ties the Accessibility permission to the designated requirement, which for
# ad-hoc code is the build's hash, so every build would ask again. Naming only the identifier
# keeps the permission across builds; anything ad-hoc signed with this identifier gets it too.
codesign --force --sign - --identifier io.github.dewbjorn.airquake \
    -r='designated => identifier "io.github.dewbjorn.airquake"' "$app"
codesign --verify --strict "$app"

lipo -archs "$app/Contents/MacOS/airquake"
(cd "$out" && rm -f "airquake-$version-macos.zip" && ditto -c -k --keepParent Airquake.app "airquake-$version-macos.zip")
echo "$out/airquake-$version-macos.zip"
