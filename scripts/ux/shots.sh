#!/bin/bash
# Usage: scripts/ux/shots.sh [--2x|--scale=N] [out-dir]
#   --2x (or --scale=2, or KFXL_SHOT_SCALE=2.0) captures every shot at N
#   times the listed size through the KFXL_CAPTURE_SIZE hook, with
#   KFXL_CAPTURE_PPP=N for true HiDPI density (same logical layout, N
#   times the pixels), and defaults the output folder to
#   docs/screenshots/2x/ (docs/screenshots/<N>x/ for other scales); an
#   explicit out-dir always wins.
# The README screenshots, all from the showcase song (src/demo.rs), stopped,
# in a headless KWin. shot.sh defaults to a release build; point
# KFXL_BIN at a debug build to capture from one (captures suppress the
# debug-only egui overlays). KFXL_LANG defaults to en here so the
# screenshots are English even on a Ukrainian desktop.
set -u
root="$(cd "$(dirname "$0")/../.." && pwd)"
scale=${KFXL_SHOT_SCALE:-1}
dir=""
for arg in "$@"; do
  case "$arg" in
    --2x) scale=2 ;;
    --scale=*) scale=${arg#--scale=} ;;
    -*) echo "Unknown option: $arg (usage: shots.sh [--2x|--scale=N] [out-dir])" >&2; exit 2 ;;
    *) dir=$arg ;;
  esac
done
if ! awk -v s="$scale" 'BEGIN { exit !(s > 0) }'; then
  echo "Invalid scale: $scale" >&2
  exit 2
fi
if [ -z "$dir" ]; then
  if awk -v s="$scale" 'BEGIN { exit !(s == 2) }'; then
    dir="$root/docs/screenshots/2x"
  elif awk -v s="$scale" 'BEGIN { exit !(s != 1) }'; then
    dir="$root/docs/screenshots/${scale}x"
  else
    dir="$root/docs/screenshots"
  fi
fi
shot="$(dirname "$0")/shot.sh"
mkdir -p "$dir"
export KFXL_LANG="${KFXL_LANG:-en}"
export KFXL_CAPTURE_DEMO=1 KFXL_CAPTURE_STOPPED=1
# file            size        mode                    extra env
while read -r file size mode env; do
  [ -z "$file" ] && continue
  scaled_size=$(awk -v s="$scale" -v wh="$size" \
    'BEGIN { split(wh, a, "x"); printf "%dx%d", a[1] * s + 0.5, a[2] * s + 0.5 }')
  env KFXL_CAPTURE_SIZE="$scaled_size" KFXL_CAPTURE_PPP="$scale" ${env//,/ } "$shot" "$dir/$file" "$mode" 3000
done <<'LIST'
workspace.png 1600x900 --capture-rack KFXL_CAPTURE_SONG=1,KFXL_CAPTURE_POS=12,KFXL_CAPTURE_BAR_W=40
mixer.png 1366x768 --capture-mixer KFXL_CAPTURE_SONG=1
roll.png 1366x768 --capture-roll KFXL_CAPTURE_INSTRUMENT=Vocal
tide.png 1366x768 --capture-instrument KFXL_CAPTURE_INSTRUMENT=Pad
forge.png 1366x768 --capture-instrument KFXL_CAPTURE_INSTRUMENT=Riser
sampler.png 1366x768 --capture-instrument KFXL_CAPTURE_INSTRUMENT=Texture
genres.png 1366x768 --capture-rack KFXL_CAPTURE_WELCOME=genres
LIST
