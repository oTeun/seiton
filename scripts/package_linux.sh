#!/usr/bin/env bash
# Linux packages for a built Seiton binary: a .tar.gz, a .deb and (when `appimagetool` is
# available) an AppImage. Used by the release workflow; runs locally the same way:
#
#   CARGO_PROFILE_RELEASE_OPT_LEVEL=s cargo build --release -p seiton   # as the release does
#   scripts/package_linux.sh target/release/seiton 0.2.0 dist
#
# Every package installs the same tree: bin/seiton, the desktop entry
# (packaging/linux/seiton.desktop), hicolor icons from assets/icon/ and the license files.
# The desktop entry, the icon and the window's app id are all `seiton`.
#
# Environment:
#   APPIMAGETOOL  appimagetool to use (default: `appimagetool` from PATH; skipped when absent)
#   REQUIRE_APPIMAGE=1  fail instead of skipping the AppImage (set by the release workflow)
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

machine=$(uname -m)
case "$machine" in
  x86_64) deb_arch=amd64 ;;
  aarch64 | arm64) machine=aarch64; deb_arch=arm64 ;;
  *) echo "error: unsupported architecture $machine" >&2; exit 1 ;;
esac

warn() {
  # A GitHub Actions annotation in CI, a plain line elsewhere.
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::warning::$*"; else echo "warning: $*" >&2; fi
}

mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# --- Shared install tree (prefix /usr) -------------------------------------------------------
stage_tree() {
  local dest=$1
  install -Dm755 "$binary" "$dest/usr/bin/seiton"
  install -Dm644 "$root/packaging/linux/seiton.desktop" "$dest/usr/share/applications/seiton.desktop"
  for f in LICENSE THIRD_PARTY_NOTICES.md README.md; do
    install -Dm644 "$root/$f" "$dest/usr/share/doc/seiton/$f"
  done
  # App icon (assets/icon/, added with the app icon in #18). Optional so packaging still
  # works on a tree without it; the AppImage needs it and is skipped then.
  local icons=0 png size
  for png in "$root"/assets/icon/png/seiton-*.png; do
    [ -e "$png" ] || continue
    size=$(basename "$png" .png)
    size=${size#seiton-}
    install -Dm644 "$png" "$dest/usr/share/icons/hicolor/${size}x${size}/apps/seiton.png"
    icons=$((icons + 1))
  done
  if [ -e "$root/assets/icon/seiton.svg" ]; then
    install -Dm644 "$root/assets/icon/seiton.svg" "$dest/usr/share/icons/hicolor/scalable/apps/seiton.svg"
    icons=$((icons + 1))
  fi
  [ "$icons" -gt 0 ]
}

have_icon=1
stage_tree "$work/tree" || have_icon=0
[ "$have_icon" = 1 ] || warn "no app icon under assets/icon/: packages ship without one"

if command -v desktop-file-validate > /dev/null; then
  desktop-file-validate "$work/tree/usr/share/applications/seiton.desktop"
fi

# --- Tarball: extract anywhere, run bin/seiton ------------------------------------------------
name="seiton-$version-linux-$machine"
mkdir -p "$work/tar/$name"
cp -a "$work/tree/usr/." "$work/tar/$name/"
tar -C "$work/tar" -czf "$out/$name.tar.gz" "$name"
echo "built $out/$name.tar.gz"

# --- .deb -------------------------------------------------------------------------------------
deb="$work/deb"
cp -a "$work/tree" "$deb"
mkdir -p "$deb/DEBIAN"
# Libraries the binary links against (dpkg-shlibdeps when available), plus the ones gpui
# loads at runtime with dlopen (not visible to dpkg-shlibdeps).
depends="libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-xcb1, libxcb1, libvulkan1"
shlibs=
if command -v dpkg-shlibdeps > /dev/null; then
  mkdir -p "$work/shlibs/debian"
  printf 'Source: seiton\n\nPackage: seiton\nArchitecture: any\n' > "$work/shlibs/debian/control"
  if shlibs=$(cd "$work/shlibs" && dpkg-shlibdeps -O -e"$deb/usr/bin/seiton" 2> /dev/null); then
    shlibs=${shlibs#shlibs:Depends=}
  else
    shlibs=
    warn "dpkg-shlibdeps failed; using the fixed dependency list"
  fi
fi
depends="${shlibs:-libc6}, $depends"
installed_kb=$(du -sk "$deb/usr" | cut -f1)
# dpkg reads "-" as the Debian revision (1.0.0-rc.1 would sort after 1.0.0); "~" sorts before.
deb_version=${version//-/\~}
cat > "$deb/DEBIAN/control" << EOF
Package: seiton
Version: $deb_version
Architecture: $deb_arch
Maintainer: Seiton <https://github.com/oTeun/seiton>
Installed-Size: $installed_kb
Depends: $depends
Recommends: mpv, xdg-utils
Section: video
Priority: optional
Homepage: https://github.com/oTeun/seiton
Description: Offline-first desktop anime tracker
 Seiton tracks the anime you watch, syncs your list with AniList and recognizes
 what mpv is playing. Your list lives in a local database and works offline.
EOF
deb_file="$out/seiton_${version}_${deb_arch}.deb"
dpkg-deb --root-owner-group -Zxz --build "$deb" "$deb_file" > /dev/null
echo "built $deb_file"

# --- AppImage ---------------------------------------------------------------------------------
no_appimage() {
  if [ "${REQUIRE_APPIMAGE:-}" = 1 ]; then
    echo "error: $*" >&2
    exit 1
  fi
  warn "$*"
}
tool=${APPIMAGETOOL:-$(command -v appimagetool || true)}
if [ -z "$tool" ]; then
  no_appimage "appimagetool not found: no AppImage"
elif [ "$have_icon" = 0 ]; then
  no_appimage "an AppImage needs the app icon: no AppImage"
else
  app="$work/Seiton.AppDir"
  cp -a "$work/tree" "$app"
  ln -s usr/bin/seiton "$app/AppRun"
  ln -s usr/share/applications/seiton.desktop "$app/seiton.desktop"
  if [ -e "$app/usr/share/icons/hicolor/256x256/apps/seiton.png" ]; then
    ln -s usr/share/icons/hicolor/256x256/apps/seiton.png "$app/seiton.png"
  else
    ln -s usr/share/icons/hicolor/scalable/apps/seiton.svg "$app/seiton.svg"
  fi
  image="$out/Seiton-$version-$machine.AppImage"
  # No FUSE on CI runners and containers: let the tool extract itself instead of mounting.
  APPIMAGE_EXTRACT_AND_RUN=1 ARCH=$machine VERSION=$version "$tool" --no-appstream "$app" "$image"
  echo "built $image"
fi
