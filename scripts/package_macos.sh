#!/usr/bin/env bash
# macOS package for a built Seiton binary: Seiton.app inside a .dmg. Used by the release
# workflow; runs locally the same way on a Mac:
#
#   cargo build --release -p seiton
#   scripts/package_macos.sh target/release/seiton 0.2.0 dist
#
# Signing and notarization are optional and only happen when their variables are set:
#   MACOS_SIGNING_IDENTITY  "Developer ID Application: ..." identity in the keychain;
#                           without it the app is ad-hoc signed (Gatekeeper asks on first open)
#   APPLE_ID, APPLE_TEAM_ID, APPLE_APP_PASSWORD
#                           notarize and staple the .dmg (needs the signing identity too)
set -euo pipefail

if [ $# -ne 3 ]; then
  echo "usage: $0 <seiton binary> <version> <output dir>" >&2
  exit 2
fi
binary=$1
version=$2
out=$3
root=$(cd "$(dirname "$0")/.." && pwd)

[ -x "$binary" ] || { echo "error: $binary is not an executable" >&2; exit 1; }
if ! [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$ ]]; then
  echo "error: version '$version' is not major.minor.patch" >&2
  exit 1
fi

warn() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::warning::$*"; else echo "warning: $*" >&2; fi
}

case "$(lipo -archs "$binary" 2> /dev/null || uname -m)" in
  *x86_64*arm64* | *arm64*x86_64*) arch=universal ;;
  *arm64*) arch=arm64 ;;
  *) arch=x86_64 ;;
esac

mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# --- Seiton.app -------------------------------------------------------------------------------
app="$work/dmg/Seiton.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m755 "$binary" "$app/Contents/MacOS/seiton"
# CFBundleVersion must be numeric, so drop any pre-release suffix there.
numeric=${version%%[-+]*}
sed -e "s/@VERSION@/$version/g" -e "s/@BUNDLE_VERSION@/$numeric/g" \
  "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
for f in LICENSE THIRD_PARTY_NOTICES.md README.md; do
  cp "$root/$f" "$app/Contents/Resources/"
done

# App icon from the PNGs in assets/icon/ (added with the app icon in #18).
iconset="$work/seiton.iconset"
mkdir -p "$iconset"
for pair in 16:16x16 32:16x16@2x 32:32x32 64:32x32@2x 128:128x128 256:128x128@2x \
  256:256x256 512:256x256@2x 512:512x512; do
  png="$root/assets/icon/png/seiton-${pair%%:*}.png"
  if [ -e "$png" ]; then cp "$png" "$iconset/icon_${pair#*:}.png"; fi
done
if [ -n "$(ls -A "$iconset")" ]; then
  iconutil -c icns -o "$app/Contents/Resources/seiton.icns" "$iconset"
else
  warn "no app icon under assets/icon/: the app uses the generic icon"
fi

# --- Signing ----------------------------------------------------------------------------------
identity=${MACOS_SIGNING_IDENTITY:-}
if [ -n "$identity" ]; then
  codesign --force --options runtime --timestamp --sign "$identity" "$app"
else
  warn "MACOS_SIGNING_IDENTITY not set: ad-hoc signed, not notarized"
  codesign --force --sign - "$app"
fi
codesign --verify --strict --verbose=2 "$app"

# --- .dmg -------------------------------------------------------------------------------------
ln -s /Applications "$work/dmg/Applications"
dmg="$out/Seiton-$version-macos-$arch.dmg"
rm -f "$dmg"
hdiutil create -volname "Seiton $version" -srcfolder "$work/dmg" -fs HFS+ -format UDZO -ov "$dmg"

if [ -n "$identity" ]; then
  codesign --force --timestamp --sign "$identity" "$dmg"
  if [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_APP_PASSWORD:-}" ]; then
    xcrun notarytool submit "$dmg" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" \
      --password "$APPLE_APP_PASSWORD" --wait
    xcrun stapler staple "$dmg"
  else
    warn "APPLE_ID / APPLE_TEAM_ID / APPLE_APP_PASSWORD not set: signed but not notarized"
  fi
fi
echo "built $dmg"
