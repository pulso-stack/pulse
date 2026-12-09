#!/bin/bash
#
# build-macos.sh - Builds Pulso.app and the .dmg. Runs on GitHub Actions (macOS), not on the PC.
#
# Usage: tools/build-macos.sh VERSION PT_URL PT_SHA256 PT_VERSION
# Output: dist/Pulso-VERSION-macOS.dmg

set -euo pipefail

VERSION="$1"
PT_URL="$2"
PT_SHA256="$3"
PT_VERSION="$4"

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
APP="$DIST/Pulso.app"
rm -rf "$APP" "$DIST/dmg"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/macos"

# Executable and dashboard files
cp "$ROOT/macos/app/Pulso" "$APP/Contents/MacOS/Pulso"
cp "$ROOT/index.html" "$APP/Contents/Resources/"
cp "$ROOT"/macos/*.sh "$ROOT/macos/server.pl" "$APP/Contents/Resources/macos/"
cp "$ROOT/LICENSE" "$APP/Contents/Resources/"
chmod +x "$APP/Contents/MacOS/Pulso" "$APP"/Contents/Resources/macos/*

# adb version the app downloads (its SHA-256 is checked during the build)
cat > "$APP/Contents/Resources/platform-tools.env" <<EOF
PT_URL="$PT_URL"
PT_SHA256="$PT_SHA256"
PT_VERSION="$PT_VERSION"
EOF

# .icns icon from the 1024 px PNG
ICONSET="$DIST/AppIcon.iconset"
rm -rf "$ICONSET"; mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$ROOT/assets/pulso.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$ROOT/assets/pulso.png" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$ICONSET"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>               <string>Pulso</string>
    <key>CFBundleDisplayName</key>        <string>Pulso</string>
    <key>CFBundleIdentifier</key>         <string>io.github.pulso</string>
    <key>CFBundleExecutable</key>         <string>Pulso</string>
    <key>CFBundleIconFile</key>           <string>AppIcon</string>
    <key>CFBundlePackageType</key>        <string>APPL</string>
    <key>CFBundleShortVersionString</key> <string>$VERSION</string>
    <key>CFBundleVersion</key>            <string>$VERSION</string>
    <key>LSMinimumSystemVersion</key>     <string>12.0</string>
    <key>LSUIElement</key>                <true/>
    <key>NSHumanReadableCopyright</key>   <string>MIT License</string>
</dict>
</plist>
EOF
plutil -lint "$APP/Contents/Info.plist"

# "Ad hoc" signature (no Apple certificate): it only guarantees the contents were not changed.
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"

# .dmg with a shortcut to Applications and instructions
mkdir -p "$DIST/dmg"
cp -R "$APP" "$DIST/dmg/"
ln -s /Applications "$DIST/dmg/Applications"
cat > "$DIST/dmg/How to open.txt" <<'EOF'
Pulso - your computer's dashboard on your phone screen

1. Drag Pulso to the Applications folder.
2. Open Pulso from the Applications folder.
3. macOS will warn that it cannot verify the app (it is open source and does not have Apple's
   paid certificate). Open System Settings > Privacy & Security, scroll to the bottom and
   click "Open Anyway". This is only needed the first time.
4. The first time, Pulso offers to download the Android tools (adb) straight from Google.
5. Plug the phone in over USB with "USB debugging" turned on and confirm on the phone.

To stop: open Pulso again and choose "Stop Pulso".

To uninstall: open Pulso, choose "Don't start at login" (if you turned it on) and then
"Stop Pulso"; move Pulso to the Trash and delete the folder
~/Library/Application Support/Pulso (in Finder: Go > Go to Folder).
Source code, checksums and build attestations: https://github.com/pulso-stack/pulse/releases
EOF
DMG="$DIST/Pulso-$VERSION-macOS.dmg"
rm -f "$DMG"
# hdiutil sometimes fails with "Resource busy" on GitHub runners: try a few times.
for attempt in 1 2 3 4 5; do
    if hdiutil create -volname "Pulso" -srcfolder "$DIST/dmg" -ov -format UDZO "$DMG"; then break; fi
    [ "$attempt" -eq 5 ] && { echo "hdiutil failed 5 times"; exit 1; }
    sleep $((attempt * 5))
done
rm -rf "$DIST/dmg"
echo "Done: $DMG"
