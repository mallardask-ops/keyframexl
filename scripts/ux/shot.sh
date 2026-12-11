#!/bin/bash
# Usage: scripts/ux/shot.sh out.png mode [ms] [script-file]  (extra env passes through;
# KFXL_CAPTURE_SIZE=WxH sets the window, e.g. doubled by shots.sh --2x)
# One screenshot of the release app at 1366x768 in a headless KWin.
out=$1; mode=$2; ms=${3:-2500}; script=$4
BIN="${KFXL_BIN:-$(cd "$(dirname "$0")/../.." && pwd)/target/release/keyframexl}"
[ -n "$script" ] && export KFXL_CAPTURE_SCRIPT="$script"
size=${KFXL_CAPTURE_SIZE:-1366x768}
cw=${size%x*}; ch=${size#*x}
case $cw in ''|*[!0-9]*) cw=1366 ;; esac
case $ch in ''|*[!0-9]*) ch=768 ;; esac
# The virtual KWin output must fit the (possibly 2x) window plus a margin,
# but never shrink below the size the 1x shots were tuned with.
kw=$((cw + 360)); [ "$kw" -lt 1960 ] && kw=1960
kh=$((ch + 220)); [ "$kh" -lt 1120 ] && kh=1120
KFXL_CAPTURE_SIZE=$size KFXL_CAPTURE_AFTER_MS=$ms timeout 90 kwin_wayland --virtual --no-lockscreen --width $kw --height $kh --socket kfxl-ux-$$ --exit-with-session "$BIN $mode $out" >/dev/null 2>&1
[ -f "$out" ] && echo "ok $out" || echo "FAILED $out"
