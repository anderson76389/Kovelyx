#!/usr/bin/env bash
# Production Wayland startup on an isolated headless compositor.
# Invoke inside a disposable loopback-only kernel netns as an unprivileged user.
set -euo pipefail
umask 077
(( $# == 2 ))
mode=$2
[[ "$mode" == local || "$mode" == account ]]
[[ $(id -u) != 0 && ! -v DISPLAY && ! -v WAYLAND_DISPLAY && ! -v SWAYSOCK ]]
test "$(ip -o link show | wc -l)" -eq 1
ip -o link show | grep -q ': lo:'
test -z "$(ip route show)"
test -z "$(ip -6 route show default)"
: "${RUNNER_TEMP:?Use a disposable CI runner}"
[[ "$RUNNER_TEMP" = /* ]]
bin="$(realpath -e -- "$1")"
[[ -f "$bin" && -x "$bin" ]]
helper="$(realpath -e -- "$(dirname "$0")/verify-wayland.py")"
base="$(mktemp -d "$RUNNER_TEMP/wayland-profile.XXXXXXXX")"
mkdir -p "$base"/{home,config,cache,data,state,runtime}
chmod 700 "$base/runtime"
export HOME="$base/home" XDG_CONFIG_HOME="$base/config" XDG_CACHE_HOME="$base/cache"
export XDG_DATA_HOME="$base/data" XDG_STATE_HOME="$base/state" XDG_RUNTIME_DIR="$base/runtime"
export LANG=C.UTF-8 LC_ALL=C.UTF-8
unset WAYLAND_SOCKET WAYLAND_DISPLAY SWAYSOCK DISPLAY XAUTHORITY
wm=; app=
cleanup() {
  local status=$?
  # Only the exact children started by this script; never search for other sessions.
  if [[ -n "$app" ]]; then kill "$app" 2>/dev/null || true; wait "$app" 2>/dev/null || true; fi
  if [[ -n "$wm" ]]; then kill "$wm" 2>/dev/null || true; wait "$wm" 2>/dev/null || true; fi
  # The logs and screenshot are disposable data and are never exported.
  rm -rf -- "$base"
  return "$status"
}
trap cleanup EXIT
cat > "$base/sway.conf" <<'CFG'
xwayland disable
output * mode 1600x1000
output * scale 1
output * bg #0d0d0d solid_color
default_border none
default_floating_border none
focus_follows_mouse no
CFG
# Configure only the private compositor backend/renderer, not app security or GPU policy.
WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=1 \
  sway --config "$base/sway.conf" >"$base/sway.log" 2>&1 & wm=$!
sock="$XDG_RUNTIME_DIR/sway-ipc.$(id -u).$wm.sock"
ipc(){ timeout 5s swaymsg -r -s "$sock" "$@"; }
read_state(){
  ipc -t get_outputs >"$base/outputs.json" && ipc -t get_seats >"$base/seats.json"
}
out=
for ((i=0;i<150;i++)); do
  if ! kill -0 "$wm" 2>/dev/null; then echo 'Private Sway failed before ready.' >&2; exit 1; fi
  if [[ -S "$sock" && -O "$sock" ]] && read_state 2>/dev/null; then
    if out="$(python3 "$helper" output "$base/outputs.json" "$base/seats.json")"; then break; fi
  fi
  sleep .1
done
[[ "$out" =~ ^HEADLESS-[0-9]+$ ]]
shopt -s nullglob
sockets=("$XDG_RUNTIME_DIR"/wayland-*)
ways=()
for candidate in "${sockets[@]}"; do
  if [[ -S "$candidate" && -O "$candidate" && "${candidate##*/}" =~ ^wayland-[0-9]+$ ]]; then ways+=("$candidate"); fi
done
[[ "${#ways[@]}" == 1 ]]
export WAYLAND_DISPLAY="${ways[0]##*/}"
[[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" && ! -v DISPLAY ]]
# No arguments; exact binary process PID must own the single native xdg_shell view.
"$bin" >"$base/app.log" 2>&1 & app=$!
owned() {
  read_state &&
  ipc -t get_tree >"$base/tree.json" &&
  python3 "$helper" owned "$base/outputs.json" "$base/seats.json" "$base/tree.json" "$app"
}
cid=
for ((i=0;i<300;i++)); do
  if ! kill -0 "$app" 2>/dev/null; then echo 'Application exited before native Wayland mapping.' >&2; exit 1; fi
  if ! kill -0 "$wm" 2>/dev/null; then echo 'Compositor exited before native Wayland mapping.' >&2; exit 1; fi
  if cid="$(owned 2>/dev/null)"; then break; fi
  sleep .1
done
[[ "$cid" =~ ^[1-9][0-9]*$ ]]
echo 'Expected child PID owns a single foreground visible xdg-shell view on the isolated headless output.'
check_screen() {
  # Recognize the initial screen offline. Never enter or submit credentials.
  convert "$base/frame.png" -colorspace Gray -resize 180% -negate "$base/form.png" || return 1
  local psm
  if [[ "$mode" == local ]]; then
    for psm in 11 6; do
      timeout 10s tesseract "$base/form.png" "$base/ocr" -l eng --psm "$psm" >/dev/null 2>&1 || continue
      if python3 "$helper" labels "$base/ocr.txt"; then return 0; fi
    done
    return 1
  fi
  # This is read-only. The synthetic login test separately checks exact click targets.
  # Icons can be read as part of a field label, so look for several independent landmarks.
  for psm in 11 6; do
    timeout 10s tesseract "$base/form.png" "$base/ocr" -l eng --psm "$psm" >/dev/null 2>&1 || continue
    if python3 - "$base/ocr.txt" <<'PY'
from pathlib import Path
import re
import sys
text = " ".join(re.findall("[a-z]+", Path(sys.argv[1]).read_text().lower()))
details = ("email", "password", "library and progress", "continue without account", "sign up", "sign in with link")
found = [label for label in details if label in text]
if "welcome back" in text and "sign in" in text and len(found) >= 2:
    print("Verified the sign-in form on Wayland.")
    sys.exit(0)
sys.exit(1)
PY
    then
      return 0
    fi
  done
  return 1
}
observed=
for ((i=0;i<40;i++)); do
  kill -0 "$app" && kill -0 "$wm"
  [[ "$(owned)" == "$cid" ]]
  timeout 5s grim -o "$out" "$base/frame.png"
  # OCR remains local; never print non-fixed recognized strings.
  if observed="$(check_screen)"; then break; fi
  sleep .25
done
if [[ -n "$observed" ]]; then printf '%s\n' "$observed"; else echo "Missing expected $mode screen. Checking native close independently." >&2; fi
# Recheck identity/focus just before closing. Sway's kill command requests normal
# xdg_toplevel.close for an xdg-shell client. It is not a Unix signal to the process.
[[ "$(owned)" == "$cid" ]]
ipc "[con_id=$cid] kill" >"$base/close.json"
python3 "$helper" command "$base/close.json"
for ((i=0;i<150;i++)); do
  if ! kill -0 "$app" 2>/dev/null; then
    wait "$app"
    app=
    echo 'Owned production Wayland client exited zero after normal xdg-shell close.'
    [[ -n "$observed" ]] || { echo "Could not verify the $mode start screen." >&2; exit 1; }
    exit 0
  fi
  sleep .1
done
echo 'Application did not exit after normal Wayland close request.' >&2
exit 1
