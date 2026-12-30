#!/usr/bin/env bash
# Real X11 window-manager smoke; not physical GPU, Wayland, or app parity.
set -euo pipefail
binary="$(realpath -e -- "$1")"
scratch="$(mktemp -d "${RUNNER_TEMP:-/tmp}/nuvio-x11.XXXXXXXX")"
app_pid=
wm_pid=
finish() {
  local error=$?
  if ((error)); then
    for log in "$scratch"/*.log; do [[ ! -f $log ]] || tail -n 40 "$log" >&2; done
  fi
  if [[ -n $app_pid ]]; then kill "$app_pid" 2>/dev/null || true; fi
  if [[ -n $wm_pid ]]; then kill "$wm_pid" 2>/dev/null || true; fi
}
trap finish EXIT
export HOME="$scratch/home" XDG_CONFIG_HOME="$scratch/config" XDG_CACHE_HOME="$scratch/cache"
export XDG_DATA_HOME="$scratch/data" XDG_STATE_HOME="$scratch/state" XDG_RUNTIME_DIR="$scratch/runtime"
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
unset WAYLAND_DISPLAY
openbox >"$scratch/wm.log" 2>&1 &
wm_pid=$!
for ((i=0;i<80;i++)); do
  if wmctrl -m >"$scratch/wm-readback" 2>/dev/null; then break; fi
  sleep .1
done
grep -qi openbox "$scratch/wm-readback"
wait_window() {
  local id
  for ((i=0;i<150;i++)); do
    kill -0 "$app_pid" 2>/dev/null || return 1
    id="$(wmctrl -lp | awk -v pid="$app_pid" '$3==pid { print $1; exit }')"
    if [[ -n $id ]] && xwininfo -id "$id" | grep -q 'Map State: IsViewable'; then
      printf '%s\n' "$id"
      return 0
    fi
    sleep .1
  done
  return 1
}
close_app() {
  wmctrl -ic "$1" # WM_DELETE_WINDOW, not a process signal.
  for ((i=0;i<100;i++)); do
    if ! kill -0 "$app_pid" 2>/dev/null; then wait "$app_pid"; app_pid=; return 0; fi
    sleep .1
  done
  return 1
}
"$binary" >"$scratch/startup.log" 2>&1 &
app_pid=$!
id="$(wait_window)"
close_app "$id"
printf '%s\n' 'No-argument window mapped and exited zero after window-manager close; no auth or Home claim.'

ffmpeg -v error -f lavfi -i 'color=c=red:s=640x360:r=12:d=30,drawbox=x=320:y=0:w=320:h=360:color=blue:t=fill' \
  -c:v mpeg4 -threads 2 "$scratch/video.mp4"
"$binary" "$scratch/video.mp4" >"$scratch/media.log" 2>&1 &
app_pid=$!
id="$(wait_window)"
for ((i=0;i<100;i++)); do
  import -window "$id" "$scratch/frame.png"
  if python3 - "$scratch/frame.png" <<'PY'
from PIL import Image
import sys
with Image.open(sys.argv[1]) as image:
    pixel = image.convert("RGB")
    w, h = pixel.size
    r = pixel.getpixel((w // 3, h // 2))
    b = pixel.getpixel((2 * w // 3, h // 2))
    assert r[0] > 170 and r[2] < 60 and b[2] > 170 and b[0] < 60
PY
  then
    close_app "$id"
    printf '%s\n' 'Standalone generated red/blue video painted in real X11 window; WM close exited zero.'
    exit 0
  fi
  sleep .1
done
exit 1
