#!/bin/sh
# Builds Airquake.app as a universal binary for Intel and Apple silicon Macs.
# Needs the aarch64-apple-darwin and x86_64-apple-darwin Rust targets.
set -eu

cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=target/macos
app="$out/Airquake.app"

cargo build --release --locked --target aarch64-apple-darwin
cargo build --release --locked --target x86_64-apple-darwin

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/airquake" \
    target/aarch64-apple-darwin/release/airquake \
    target/x86_64-apple-darwin/release/airquake

iconset="$out/airquake.iconset"
rm -rf "$iconset"
mkdir -p "$iconset"
for size in 16 32 128 256; do
    sips -z $size $size assets/airquake.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z $double $double assets/airquake.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/airquake.icns"
rm -rf "$iconset"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key>
	<string>Airquake</string>
	<key>CFBundleDisplayName</key>
	<string>Airquake</string>
	<key>CFBundleIdentifier</key>
	<string>io.github.dewbjorn.airquake</string>
	<key>CFBundleExecutable</key>
	<string>airquake</string>
	<key>CFBundleIconFile</key>
	<string>airquake</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$version</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>LSUIElement</key>
	<true/>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
EOF

# ad hoc: Apple silicon runs only signed code, and macOS keys the Accessibility permission to the signature
codesign --force --sign - "$app"

ditto -c -k --keepParent "$app" "$out/airquake-macos.zip"
echo "$app"
