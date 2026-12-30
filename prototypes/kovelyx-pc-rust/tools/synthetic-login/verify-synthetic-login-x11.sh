#!/usr/bin/env bash
# Invoke inside a disposable, loopback-only kernel net namespace, after Xvfb/dbus isolation.
set -euo pipefail
bin=$(realpath -e -- "$1")
helper=$(realpath -e -- "$(dirname "$0")/check-login-ocr.py")
contract=$(realpath -e -- "$(dirname "$0")/password-grant.py")
port=18765
[[ "$DISPLAY" =~ ^:[0-9]+(\.[0-9]+)?$ ]]
umask 077
test "$(ip -o link show | wc -l)" -eq 1
ip -o link show | grep -q ': lo:'
test -z "$(ip route show)"
test -z "$(ip -6 route show default)"
: "${RUNNER_TEMP:?Use a disposable CI runner}"
base=$(mktemp -d "$RUNNER_TEMP/local-profile.XXXXXXXX")
mkdir -p "$base"/{home,config,cache,data,state,runtime}
chmod 700 "$base/runtime"
export HOME="$base/home" XDG_CONFIG_HOME="$base/config" XDG_CACHE_HOME="$base/cache" XDG_DATA_HOME="$base/data" XDG_STATE_HOME="$base/state" XDG_RUNTIME_DIR="$base/runtime" LANG=C.UTF-8 LC_ALL=C.UTF-8
unset WAYLAND_DISPLAY
wm=; app=; server=
cleanup(){
  if [[ -n "$app" ]]; then kill "$app" 2>/dev/null || true; fi
  if [[ -n "$wm" ]]; then kill "$wm" 2>/dev/null || true; fi
  if [[ -n "$server" ]]; then kill "$server" 2>/dev/null || true; fi
  # Only this invocation's generated raster and OCR files, never uploaded.
  for file in client.png right.png ocr.tsv; do test ! -f "$base/$file" || rm -- "$base/$file"; done
}
trap cleanup EXIT
# Openbox may not publish _NET_CLIENT_LIST until the first client maps. A live,
# identified WM is sufficient to launch our own process, never to operate it.
# wait_app_window independently requires the readable client list and viewability.
wait_wm(){
  local info clients transient=0
  for ((i=0;i<100;i++)); do
    if ! kill -0 "$wm" 2>/dev/null; then
      echo 'Openbox exited before WM identification.' >&2; return 1
    fi
    if info=$(wmctrl -m 2>/dev/null) && grep -qi openbox <<<"$info"; then
      if clients=$(wmctrl -lp 2>/dev/null); then
        echo 'Openbox identified; initial client list readable.' >&2
      else
        echo 'Openbox identified; initial client list not yet readable. Launch only.' >&2
      fi
      return 0
    fi
    transient=$((transient+1)); sleep .1
  done
  printf 'WM identification deadline: openbox_identified=0 retries=%d\n' "$transient" >&2
  return 1
}
wait_app_window(){
  local clients candidate seen_list=0 seen_owner=0 transient=0
  win=
  for ((i=0;i<200;i++)); do
    if ! kill -0 "$app" 2>/dev/null; then echo 'Application exited before mapping its client window.' >&2; return 1; fi
    if ! kill -0 "$wm" 2>/dev/null; then echo 'Window manager exited while waiting for app.' >&2; return 1; fi
    if clients=$(wmctrl -lp 2>/dev/null); then
      seen_list=1
      # Require the PID from the process we just launched, not the title of another window.
      candidate=$(awk -v pid="$app" '$3==pid && $1 ~ /^0x[0-9a-fA-F]+$/ {print $1; exit}' <<<"$clients")
      if [[ -n "$candidate" ]]; then
        seen_owner=1
        if xwininfo -id "$candidate" 2>/dev/null | grep -q 'Map State: IsViewable'; then
          win=$candidate
          echo 'Expected application PID owns a viewable client window.' >&2
          return 0
        fi
      fi
    else
      transient=$((transient+1))
    fi
    sleep .1
  done
  printf 'App window deadline: client_list_readable=%d matching_pid_seen=%d transient_list_errors=%d viewable=0\n' "$seen_list" "$seen_owner" "$transient" >&2
  return 1
}
python3 -B "$contract" --port "$port" --receipt "$base/receipt.json" >/dev/null 2>&1 & server=$!
receipt_check(){
  python3 - "$base/receipt.json" "$1" <<'PYR'
import json,sys
try:
    x=json.load(open(sys.argv[1]))
    assert type(x['synthetic_password_grants_accepted']) is int
    assert type(x['synthetic_requests_refused']) is int
    assert type(x['unsupported_routes']) is int
    assert x['synthetic_password_grants_accepted']==int(sys.argv[2])
    assert x['synthetic_requests_refused']==0
    assert x['unsupported_routes']>=0
except (OSError,ValueError,TypeError,KeyError,AssertionError): sys.exit(1)
PYR
}
listener=0
for ((i=0;i<80;i++)); do
  kill -0 "$server" 2>/dev/null || { echo 'Synthetic server exited.' >&2; exit 1; }
  if ss -ltnH "sport = :$port" | awk -v target="127.0.0.1:$port" '$4==target {n++} END {exit n!=1}' && receipt_check 0; then listener=1; break; fi
  sleep .1
done
((listener)) || { echo 'Synthetic listener / zero receipt not established.' >&2; exit 1; }
openbox >/dev/null 2>&1 & wm=$!
wait_wm
"$bin" >/dev/null 2>&1 & app=$!
wait_app_window
# Re-check the discovered client's visibility after WM operations. Fail closed if
# either operation failed; do not capture another window or click stale coordinates.
if ! wmctrl -ir "$win" -b add,maximized_vert,maximized_horz 2>/dev/null; then echo 'Maximize request failed.' >&2; exit 1; fi
if ! wmctrl -ia "$win" 2>/dev/null; then echo 'Activate request failed.' >&2; exit 1; fi
if ! xwininfo -id "$win" 2>/dev/null | grep -q 'Map State: IsViewable'; then echo 'Application client not viewable after activation.' >&2; exit 1; fi
# Require the exact launched app, visible client and active focus before any
# capture, keystroke or click. Only observed coordinates drive clicks.
owned_focus(){
  local clients active
  kill -0 "$server" 2>/dev/null && kill -0 "$app" 2>/dev/null && kill -0 "$wm" 2>/dev/null || return 1
  clients=$(wmctrl -lp 2>/dev/null) || return 1
  awk -v pid="$app" -v id="$win" '$1==id && $3==pid {n++} END {exit n!=1}' <<<"$clients" || return 1
  xwininfo -id "$win" 2>/dev/null | grep -q 'Map State: IsViewable' || return 1
  active=$(xprop -root _NET_ACTIVE_WINDOW 2>/dev/null | sed -n 's/.*window id # \(0x[0-9a-fA-F]*\).*/\1/p')
  [[ "$active" =~ ^0x[0-9a-fA-F]+$ && "$win" =~ ^0x[0-9a-fA-F]+$ ]] && ((active == win))
}
capture(){
  owned_focus || return 1
  import -window "$win" "$base/client.png" >/dev/null 2>&1 || return 1
  read -r width height < <(identify -format '%w %h\n' "$base/client.png") || return 1
  [[ "$width" =~ ^[0-9]+$ && "$height" =~ ^[0-9]+$ ]] || return 1
  ((width>=1200 && width<=1600 && height>=750 && height<=1000)) || return 1
  offset=$((width/2)); right=$((width-offset))
  # OCR misses gray text on black, and the dark label of the white button. The button, as the only large
  # bright area, is turned over, and then the whole pane to dark text on a light page. Nothing moves.
  convert "$base/client.png" -crop "${right}x${height}+${offset}+0" +repage -colorspace Gray \
    \( +clone -threshold 50% -resize 50% -morphology Close Square:4 -morphology Open Square:10 \
      -resize "${right}x${height}!" -threshold 50% \) \
    -compose Difference -composite -level 0,35% -negate "$base/right.png" >/dev/null 2>&1 || return 1
}
fixed_client_size(){
  local dimensions
  owned_focus || return 1
  dimensions=$(xwininfo -id "$win" 2>/dev/null | awk '/^[[:space:]]*Width:/ {w=$2} /^[[:space:]]*Height:/ {h=$2} END {if(w>0 && h>0) print w,h; else exit 1}') || return 1
  [[ "$dimensions" == "$width $height" ]]
}
read_state(){
  local stage=$1 target=${2:-} pos
  for ((k=0;k<20;k++)); do
    if capture && tesseract "$base/right.png" "$base/ocr" -l eng --psm "$mode" tsv 2>/dev/null; then
      if [[ -n "$target" ]]; then
        if pos=$(python3 "$helper" "$base/ocr.tsv" "$offset" "$width" "$height" "$stage" "$base/labels.json" --target "$target"); then printf '%s\n' "$pos"; return 0; fi
      elif python3 "$helper" "$base/ocr.tsv" "$offset" "$width" "$height" "$stage" "$base/labels.json"; then return 0; fi
    fi
    sleep .2
  done
  return 1
}
ready=0
for ((i=0;i<20;i++)); do
  if capture; then
    for mode in 11 6; do
      if tesseract "$base/right.png" "$base/ocr" -l eng --psm "$mode" tsv 2>/dev/null &&
         email_pos=$(python3 "$helper" "$base/ocr.tsv" "$offset" "$width" "$height" initial "$base/labels.json" --target email); then
        ready=1; break
      fi
    done
  fi
  ((ready)) && break
  sleep .5
done
((ready)) || { echo 'Synthetic login form four-label recognition failed.' >&2; exit 1; }
echo 'Four fixed Auth labels in the verified right client pane.'
# Credentials are original fake-only constants from the exact contract, not user data.
# Neither input is printed, and no clipboard/shared service is used.
mapfile -t synthetic < <(python3 -B - "$contract" <<'PYC'
import runpy,sys
v=runpy.run_path(sys.argv[1]); print(v['EMAIL']); print(v['PASSWORD'])
PYC
)
[[ ${#synthetic[@]} == 2 && "${synthetic[0]}" == 'gpui-positive-fixture@example.invalid' && "${synthetic[1]}" == 'fixture-only-not-a-real-password' ]]
receipt_check 0
fixed_client_size; read -r x y <<<"$email_pos"
xdotool mousemove --window "$win" "$x" "$y" click 1
owned_focus; xdotool type --clearmodifiers --delay 25 -- "${synthetic[0]}"
read_state email-entered || { echo 'Fixed labels/button changed after Email.' >&2; exit 1; }
owned_focus; xdotool key Tab
# The source-backed Tab transition advances Email to Password. The contract
# evaluates both exact values; misplaced input cannot become a positive grant.
read_state email-entered || { echo 'Fixed labels/button changed after Tab.' >&2; exit 1; }
owned_focus; xdotool type --clearmodifiers --delay 25 -- "${synthetic[1]}"
sign_pos=$(read_state password-entered 'sign in') || { echo 'Fixed Sign In control not confirmed after Password.' >&2; exit 1; }
receipt_check 0
fixed_client_size; read -r x y <<<"$sign_pos"
xdotool mousemove --window "$win" "$x" "$y" click 1
accepted=0
for ((i=0;i<100;i++)); do
  kill -0 "$server" 2>/dev/null && kill -0 "$app" 2>/dev/null || break
  if receipt_check 1; then accepted=1; break; fi
  sleep .1
done
((accepted)) || { echo 'Exactly one accepted synthetic password grant with no refused grants was not observed.' >&2; exit 1; }
echo 'Native Email, Tab, Password and exact Sign In submitted one accepted fake-only grant.'
# Do not infer signed-in state: unknown downstream profile RPCs intentionally fail.
owned_focus; wmctrl -ic "$win"
for ((i=0;i<150;i++)); do
  if ! kill -0 "$app" 2>/dev/null; then
    wait "$app"; app=
    receipt_check 1 || { echo 'Unexpected further synthetic grant/refusal.' >&2; exit 1; }
    echo 'PASS: accepted synthetic password-grant contract and clean WM close. Signed-in page, profiles and restore remain unverified.'
    exit 0
  fi
  sleep .1
done
echo 'Application did not close normally.' >&2; exit 1
