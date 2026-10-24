#!/usr/bin/env bash
# UI snapshots on Linux without a display (UX.md 7): start Xvfb with Mesa's software Vulkan
# (lavapipe), run Seiton, visit every page through the command palette and save one PNG per
# page. Compare the folder before and after a UI change.
#
# Usage: scripts/ui_snapshots.sh <seiton binary> <output dir> [profile home] [WxH]
#   profile home: a HOME whose XDG data/config hold a seeded profile (list, library). Empty
#   or missing: a fresh temporary profile, so pages show their empty states.
#
# Needs: Xvfb, xdotool, ImageMagick `import`, mesa-vulkan-drivers (lavapipe).
set -eu

BIN=${1:?seiton binary}
OUT=${2:?output dir}
PROFILE=${3:-}
SIZE=${4:-1600x1000}
DISPLAY_NO=:97

mkdir -p "$OUT"
if [ -z "$PROFILE" ]; then
  PROFILE=$(mktemp -d)
  trap 'rm -rf "$PROFILE"' EXIT
fi

Xvfb "$DISPLAY_NO" -screen 0 "${SIZE}x24" >/dev/null 2>&1 &
XVFB=$!
sleep 1
export DISPLAY=$DISPLAY_NO HOME=$PROFILE
export XDG_DATA_HOME=$PROFILE/.local/share XDG_CONFIG_HOME=$PROFILE/.config
export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json
export __EGL_VENDOR_LIBRARY_FILENAMES=/nonexistent.json
"$BIN" >"$OUT/app.log" 2>&1 &
APP=$!
cleanup() { kill "$APP" "$XVFB" 2>/dev/null || true; }
trap cleanup EXIT INT TERM
sleep 6

# Open a page through the palette: its name ranks first as a prefix match (UX.md A2).
visit() {
  xdotool key ctrl+k
  sleep 0.4
  xdotool type --delay 20 "$1"
  sleep 0.3
  xdotool key Return
  # Page entrances and first-load staggers settle well within this.
  sleep "${WAIT:-2}"
  import -window root "$OUT/$2.png"
  echo "$2"
}

visit "Home" 01-home
visit "Now Playing" 02-now-playing
visit "Watching" 03-list-watching
visit "Completed" 04-list-completed
visit "Schedule" 05-schedule
visit "Search" 06-search
visit "Seasons" 07-seasons
visit "History" 08-history
visit "Statistics" 09-statistics
visit "Library" 10-library
visit "Torrents" 11-torrents
visit "Settings" 12-settings
# The palette itself, with a query that matches anime, pages and commands.
xdotool key ctrl+k
sleep 0.4
xdotool type --delay 20 "fri"
sleep 0.6
import -window root "$OUT/13-palette.png"
echo 13-palette
