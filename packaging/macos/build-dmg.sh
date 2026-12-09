#!/usr/bin/env bash
# Builds Pulso-<version>-macOS.dmg (plan 6.4 `build-macos`; minimal version created by M9,
# milestone M8 owns and extends it). macOS GitHub-hosted runner only (macos-15-intel in the
# release); nothing is compiled on a user's Mac.
#
#   VERSION=0.1.0-beta.1 OUT_DIR=dist bash packaging/macos/build-dmg.sh
#
#   1. cargo build of pulso-app for x86_64-apple-darwin and aarch64-apple-darwin
#      (`cargo auditable build` unless PULSO_AUDITABLE=0; both targets must be installed:
#      `rustup target add x86_64-apple-darwin aarch64-apple-darwin`);
#   2. lipo -> one universal binary; both architectures are checked;
#   3. Pulso.app: Info.plist from Info.plist.in (LSUIElement, io.github.pulso-stack.pulso,
#      macOS 12+), Pulso.icns from assets/brand/png (sips + iconutil);
#   4. ad-hoc code signature (no Apple Developer ID), verified with codesign --strict;
#   5. UDZO dmg (hdiutil) with Pulso.app, an Applications link and How-to-open.txt.
#
# Output in OUT_DIR: Pulso-<version>-macOS.dmg, slices/pulso-x86_64 and slices/pulso-aarch64
# (the thin binaries, for the SBOM), Pulso.app (unpacked copy).
# Respects MACOSX_DEPLOYMENT_TARGET and CARGO_NET_OFFLINE from the caller. Never sets RUSTFLAGS.
set -euo pipefail

version="${VERSION:?VERSION is required}"
out="${OUT_DIR:?OUT_DIR is required}"
if ! printf '%s' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-(beta|rc)\.[0-9]+)?$'; then
  echo "::error title=build-dmg::'$version' is not X.Y.Z, X.Y.Z-beta.N or X.Y.Z-rc.N"
  exit 1
fi
core="${version%%-*}"
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
mkdir -p "$out"
out="$(cd "$out" && pwd)"

for name in RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS; do
  if [ -n "${!name:-}" ]; then
    echo "::error title=build-dmg::$name is set; it would drop the rustflags of .cargo/config.toml"
    exit 1
  fi
done

cd "$root"
build=(build)
if [ "${PULSO_AUDITABLE:-1}" != 0 ]; then build=(auditable build); fi

# 1. Both targets.
for target in x86_64-apple-darwin aarch64-apple-darwin; do
  echo "== cargo ${build[*]} --target $target"
  cargo "${build[@]}" --release --locked -p pulso-app --target "$target"
done
mkdir -p "$out/slices"
cp target/x86_64-apple-darwin/release/pulso "$out/slices/pulso-x86_64"
cp target/aarch64-apple-darwin/release/pulso "$out/slices/pulso-aarch64"

# 2. Universal binary.
universal="$out/pulso-universal"
lipo -create -output "$universal" "$out/slices/pulso-x86_64" "$out/slices/pulso-aarch64"
lipo -verify_arch x86_64 arm64 "$universal"
lipo -info "$universal"

# 3. The bundle.
app="$out/Pulso.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
mv "$universal" "$app/Contents/MacOS/pulso"
chmod 755 "$app/Contents/MacOS/pulso"
sed -e "s/@VERSION@/$version/g" -e "s/@SHORT_VERSION@/$core/g" "$here/Info.plist.in" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

png="$root/assets/brand/png"
iconset="$(mktemp -d)/Pulso.iconset"
mkdir -p "$iconset"
sips -z 16 16 "$png/app-icon-32.png" --out "$iconset/icon_16x16.png" >/dev/null
cp "$png/app-icon-32.png" "$iconset/icon_16x16@2x.png"
cp "$png/app-icon-32.png" "$iconset/icon_32x32.png"
cp "$png/app-icon-64.png" "$iconset/icon_32x32@2x.png"
cp "$png/app-icon-128.png" "$iconset/icon_128x128.png"
cp "$png/app-icon-256.png" "$iconset/icon_128x128@2x.png"
cp "$png/app-icon-256.png" "$iconset/icon_256x256.png"
cp "$png/app-icon-512.png" "$iconset/icon_256x256@2x.png"
cp "$png/app-icon-512.png" "$iconset/icon_512x512.png"
cp "$png/app-icon-1024.png" "$iconset/icon_512x512@2x.png"
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Pulso.icns"

# 4. Ad-hoc signature (users open it once with "Open Anyway", see How-to-open.txt).
codesign --force --sign - --timestamp=none --identifier io.github.pulso-stack.pulso "$app"
codesign --verify --strict --verbose=2 "$app"
codesign -dv "$app" 2>&1 | sed 's/^/codesign: /'

# 5. The dmg.
stage="$(mktemp -d)"
cp -R "$app" "$stage/Pulso.app"
ln -s /Applications "$stage/Applications"
cp "$here/How-to-open.txt" "$stage/How-to-open.txt"
dmg="$out/Pulso-$version-macOS.dmg"
# GitHub-hosted macOS runners intermittently fail with "hdiutil: create failed - Resource busy"
# (Spotlight/XProtect touching the staging folder): retry a few times.
for attempt in 1 2 3 4 5; do
  rm -f "$dmg"
  if hdiutil create -volname "Pulso $version" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"; then
    break
  fi
  if [ "$attempt" = 5 ]; then
    echo "::error title=build-dmg::hdiutil create failed 5 times"
    exit 1
  fi
  echo "::warning title=build-dmg::hdiutil create failed (attempt $attempt), retrying"
  sleep $((attempt * 5))
done
hdiutil verify "$dmg"
rm -rf "$stage"

sha="$(shasum -a 256 "$dmg" | cut -d' ' -f1)"
echo "::notice title=macOS release file::$(basename "$dmg") sha256=$sha archs=$(lipo -archs "$app/Contents/MacOS/pulso") min_macos=${MACOSX_DEPLOYMENT_TARGET:-default}"
