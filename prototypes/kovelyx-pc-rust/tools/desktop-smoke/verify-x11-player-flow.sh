#!/usr/bin/env bash
# Invoke on disposable Linux inside a verified loopback-only kernel namespace,
# with isolated Xvfb (1600x980x24, no TCP) and dbus-run-session. Starts its own Openbox.
set -euo pipefail
bin=$(realpath -e -- "$1")
expected=$2
[[ "$expected" =~ ^[0-9a-f]{64}$ && -f "$bin" && -x "$bin" ]]
printf '%s  %s\n' "$expected" "$bin" | sha256sum --check --status
: "${RUNNER_TEMP:?Use a disposable CI runner}"
: "${DISPLAY:?Use the private X11 display}"
[[ "$DISPLAY" =~ ^:[0-9]+(\.[0-9]+)?$ ]]
test "$(ip -o link show | wc -l)" -eq 1
ip -o link show | grep -q ': lo:'
test -z "$(ip route show)"; test -z "$(ip -6 route show default)"
helper=$(realpath -e -- "$(dirname "$0")/video-phase.py")
base=$(mktemp -d "$RUNNER_TEMP/real-x11-player.XXXXXXXX")
mkdir -p "$base"/{home,config,cache,data,state,runtime}
chmod 700 "$base/runtime"
export HOME="$base/home" XDG_CONFIG_HOME="$base/config" XDG_CACHE_HOME="$base/cache" XDG_DATA_HOME="$base/data" XDG_STATE_HOME="$base/state" XDG_RUNTIME_DIR="$base/runtime" LANG=C.UTF-8 LC_ALL=C.UTF-8
unset WAYLAND_DISPLAY
wm=; app=
cleanup(){
  if [[ -n "$app" ]]; then kill "$app" 2>/dev/null || true; fi
  if [[ -n "$wm" ]]; then kill "$wm" 2>/dev/null || true; fi
  # Only this invocation's generated client capture, never copied or uploaded.
  rm -f -- "$base/client.png"
}
trap cleanup EXIT
# Generated fixture alternates red/blue halves every second. Observing both
# orientations proves moving video rather than accepting a static image.
ffmpeg -v error -f lavfi -i 'color=c=red:s=640x360:r=12:d=180' \
 -vf "drawbox=x=320:y=0:w=320:h=360:c=blue:t=fill,drawbox=x=0:y=0:w=320:h=360:c=blue:t=fill:enable='gte(mod(t,2),1)',drawbox=x=320:y=0:w=320:h=360:c=red:t=fill:enable='gte(mod(t,2),1)'" \
 -c:v mpeg4 -threads 2 -an "$base/video.mp4"
openbox >/dev/null 2>&1 & wm=$!
for ((i=0;i<100;i++)); do
  kill -0 "$wm" 2>/dev/null || { echo 'Openbox exited before readiness.' >&2; exit 1; }
  if info=$(wmctrl -m 2>/dev/null) && grep -qi openbox <<<"$info"; then break; fi
  sleep .1
done
if ((i==100)); then echo 'Openbox identification timeout.' >&2; exit 1; fi
"$bin" "$base/video.mp4" >/dev/null 2>&1 & app=$!
# All selected XIDs come from the EWMH client list of our launched app PID.
owned(){
  local clients
  clients=$(wmctrl -lp 2>/dev/null) || return 1
  awk -v pid="$app" '$3==pid && $1 ~ /^0x[0-9a-fA-F]+$/ {print $1}' <<<"$clients"
}
viewable(){ xwininfo -id "$1" 2>/dev/null | grep -q 'Map State: IsViewable'; }
wait_window(){
  local exclude=$1 ids id found
  for ((n=0;n<150;n++)); do
    kill -0 "$app" 2>/dev/null || return 1
    kill -0 "$wm" 2>/dev/null || return 1
    if ids=$(owned); then
      found=()
      while IFS= read -r id; do
        if [[ -n "$id" && "$id" != "$exclude" ]] && viewable "$id"; then found+=("$id"); fi
      done <<<"$ids"
      if [[ ${#found[@]} == 1 ]]; then echo "${found[0]}"; return 0; fi
    fi
    sleep .1
  done
  return 1
}
assert_owned_visible(){ local ids; ids=$(owned) && grep -Fxq -- "$1" <<<"$ids" && viewable "$1"; }
focus(){
  assert_owned_visible "$1" || return 1
  wmctrl -ia "$1" 2>/dev/null || return 1
  local active normalized
  for ((i=0;i<40;i++)); do
    active=$(xprop -root _NET_ACTIVE_WINDOW 2>/dev/null | sed -n 's/.*window id # \(0x[0-9a-fA-F]*\).*/\1/p')
    if [[ -n "$active" ]] && ((active == $1)); then return 0; fi
    sleep .1
  done
  return 1
}
geometry(){
  local info
  info=$(xwininfo -id "$1" 2>/dev/null) || return 1
  awk '/^[[:space:]]*Width:/ {w=$2} /^[[:space:]]*Height:/ {h=$2} END {if(w>0 && h>0) print w,h; else exit 1}' <<<"$info"
}
show_motion(){
  local id=$1 stage=$2 value seen_rb=0 seen_br=0
  for ((n=0;n<60;n++)); do
    assert_owned_visible "$id" || return 1
    # Client-only capture. Never capture the root desktop or emit any image bytes.
    if import -window "$id" "$base/client.png" >/dev/null 2>&1 &&
       value=$(/usr/bin/python3 "$helper" "$base/client.png" 2>/dev/null); then
      case "$value" in RB) seen_rb=1;; BR) seen_br=1;; esac
    fi
    if ((seen_rb && seen_br)); then printf '%s: two distinct moving red/blue video phases observed.\n' "$stage"; return 0; fi
    sleep .15
  done
  printf '%s: motion check failed (red-blue=%d blue-red=%d).\n' "$stage" "$seen_rb" "$seen_br" >&2
  return 1
}
fullscreen_state(){
  local property
  property=$(xprop -id "$1" _NET_WM_STATE 2>/dev/null) || return 1
  if [[ "$property" != _NET_WM_STATE* ]]; then return 1; fi
  if grep -Eq '(^|[ =,])_NET_WM_STATE_FULLSCREEN($|[, ])' <<<"$property"; then echo on; else echo off; fi
}
main=$(wait_window '') || { echo 'No unique visible main client for app PID.' >&2; exit 1; }
focus "$main" || { echo 'Main activation failed.' >&2; exit 1; }
# Remove hover from video and playback controls without issuing an application click.
xdotool mousemove 3 3
show_motion "$main" 'Initial main'
original=$(geometry "$main"); read -r old_w old_h <<<"$original"
printf 'Initial main client geometry: %sx%s\n' "$old_w" "$old_h"
if [[ $(fullscreen_state "$main") != off ]]; then echo 'Unexpected or unreadable initial fullscreen state.' >&2; exit 1; fi
xdotool key f
expanded=0
for ((i=0;i<100;i++)); do
  if assert_owned_visible "$main" && [[ $(fullscreen_state "$main") == on ]] && current=$(geometry "$main"); then
    read -r w h <<<"$current"
    if ((w>=old_w && h>=old_h && w*h>old_w*old_h)); then expanded=1; break; fi
  fi
  sleep .1
done
if ((!expanded)); then echo 'Fullscreen state/size change not observed.' >&2; exit 1; fi
printf 'Fullscreen main: %sx%s, WM fullscreen atom confirmed.\n' "$w" "$h"
show_motion "$main" 'Fullscreen main'
focus "$main"; xdotool key f
restored=0
for ((i=0;i<100;i++)); do
  if assert_owned_visible "$main" && [[ $(fullscreen_state "$main") == off ]] && current=$(geometry "$main") && [[ "$current" == "$original" ]]; then restored=1; break; fi
  sleep .1
done
if ((!restored)); then echo 'Fullscreen exit failed to restore atom and exact client size.' >&2; exit 1; fi
echo 'Fullscreen exit: original client size restored.'
show_motion "$main" 'Restored main'
focus "$main"; xdotool key p
pip=$(wait_window "$main") || { echo 'No unique distinct visible PiP client for app PID.' >&2; exit 1; }
[[ "$pip" != "$main" ]]
focus "$pip" || { echo 'PiP activation failed.' >&2; exit 1; }
xdotool mousemove 3 3
show_motion "$pip" 'Distinct PiP client'
focus "$main"
if ! xprop -id "$pip" _NET_WM_STATE | grep -qw _NET_WM_STATE_ABOVE; then
  echo 'PiP lost its keep-above state when the main window took focus.' >&2; exit 1
fi
xdotool windowminimize "$main"
for ((i=0;i<50;i++)); do
  if xprop -id "$main" _NET_WM_STATE | grep -qw _NET_WM_STATE_HIDDEN; then break; fi
  sleep .1
done
if ((i==50)); then echo 'Main window did not minimize.' >&2; exit 1; fi
show_motion "$pip" 'PiP with main minimized'
focus "$pip"; xdotool key p
returned=0
for ((i=0;i<100;i++)); do
  if ids=$(owned) && ! grep -Fxq -- "$pip" <<<"$ids" && assert_owned_visible "$main"; then returned=1; break; fi
  sleep .1
done
if ((!returned)); then echo 'PiP return did not remove the PiP client and restore main.' >&2; exit 1; fi
focus "$main"; xdotool mousemove 3 3
show_motion "$main" 'Main after PiP return'
wmctrl -ic "$main"
for ((i=0;i<150;i++)); do
  if ! kill -0 "$app" 2>/dev/null; then
    wait "$app"; app=
    echo 'PASS: standalone real X11 fullscreen, PiP, main return, continuing video and WM close exit 0.'
    exit 0
  fi
  sleep .1
done
echo 'Application failed to exit on WM_CLOSE.' >&2; exit 1
