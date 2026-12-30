#!/usr/bin/env bash
# Invoke inside a disposable, loopback-only kernel net namespace, after Xvfb/dbus isolation.
set -euo pipefail
bin=$(realpath -e -- "$1")
route=${2:-full}
if [[ "$route" != full && "$route" != --settings-route ]]; then
  echo 'Unsupported smoke route' >&2; exit 2
fi
(( $# <= 2 )) || exit 2
helper=$(realpath -e -- "$(dirname "$0")/text-target.py")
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
wm=; app=
cleanup(){ if [[ -n "$app" ]]; then kill "$app" 2>/dev/null || true; fi; if [[ -n "$wm" ]]; then kill "$wm" 2>/dev/null || true; fi; }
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
openbox >"$base/wm.log" 2>&1 & wm=$!
wait_wm
"$bin" >"$base/app.log" 2>&1 & app=$!
wait_app_window
# Re-check the discovered client's visibility after WM operations. Fail closed if
# either operation failed; do not capture another window or click stale coordinates.
if ! wmctrl -ir "$win" -b add,maximized_vert,maximized_horz 2>/dev/null; then echo 'Maximize request failed.' >&2; exit 1; fi
if ! wmctrl -ia "$win" 2>/dev/null; then echo 'Activate request failed.' >&2; exit 1; fi
if ! xwininfo -id "$win" 2>/dev/null | grep -q 'Map State: IsViewable'; then echo 'Application client not viewable after activation.' >&2; exit 1; fi
# Original client pixels only; crop is for OCR, never visual comparisons.
capture(){
  kill -0 "$app"
  xwininfo -id "$win" 2>/dev/null | grep -q 'Map State: IsViewable'
  import -window "$win" "$base/client.png"
  read -r width height < <(identify -format '%w %h\n' "$base/client.png")
  [[ "$width" =~ ^[0-9]+$ && "$height" =~ ^[0-9]+$ ]]
  (( width >= 1200 && width <= 1600 && height >= 750 && height <= 1000 ))
}
recognize(){
  local region=$1 psm=$2
  if [[ "$region" == settings-row ]]; then
    # Precisely the confirmed 192px expanded sidebar, not a crop of content.
    ocr_width=192
    convert "$base/client.png" -crop "${ocr_width}x${height}+0+0" +repage "$base/region.png"
  elif [[ "$region" == settings-category ]]; then
    # Settings header and category list fit the leading quarter.
    ocr_width=$((width/4))
    convert "$base/client.png" -crop "${ocr_width}x${height}+0+0" +repage "$base/region.png"
  elif [[ "$region" == sidebar ]]; then
    # Hover-expanded navigation is entirely in the leading quarter.
    # Require unique paired navigation labels before using its coordinates.
    ocr_width=$((width/4))
    convert "$base/client.png" -crop "${ocr_width}x${height}+0+0" +repage "$base/region.png"
  else
    ocr_width=$width
    cp "$base/client.png" "$base/region.png"
  fi
  tesseract "$base/region.png" "$base/ocr" -l eng --psm "$psm" tsv 2>/dev/null
}
diagnose(){
  local region=$1 psm=$2
  printf 'Fixed-label OCR diagnostics: region=%s psm=%s client=%sx%s crop=%sx%s\n' "$region" "$psm" "$width" "$height" "$ocr_width" "$height" >&2
  python3 "$helper" "$base/ocr.tsv" --width "$ocr_width" --height "$height" -- --counts >&2
}
locate(){
  local label=$1 mode=${2:-exact} region=body xy psm i status first second ax ay bx by conflict
  [[ "$mode" != sidebar ]] || region=sidebar
  [[ "$mode" != settings-row ]] || region=settings-row
  [[ "$mode" != settings-category ]] || region=settings-category
  for ((i=0;i<20;i++)); do
    capture
    # Missing in one OCR mode is acceptable. Contradictory matches, including
    # a duplicate in either mode, are not. Agreeing results use the first raw
    # recognized center, never a manufactured averaged coordinate.
    first=; second=; conflict=0
    for psm in 11 6; do
      recognize "$region" "$psm"
      if xy=$(python3 "$helper" "$base/ocr.tsv" "$label" --mode "$mode" --width "$ocr_width" --height "$height"); then
        if [[ -z "$first" ]]; then first=$xy; else second=$xy; fi
      else
        status=$?
        if ((status != 1)); then conflict=1; fi
      fi
    done
    if [[ "$mode" == settings-category ]]; then
      # Category results encode (x,y,exact,header-x,header-y) per mode.
      # Require both unique observed words and matching header AND category
      # geometry; at least one mode must recognize both exact lines.
      if [[ -n "$first" && -n "$second" ]]; then
        local -a category_first category_second
        read -r -a category_first <<<"$first"
        read -r -a category_second <<<"$second"
        if ! first=$(python3 "$helper" --agree-category "${category_first[@]}" "${category_second[@]}"); then
          conflict=1
        fi
      else
        conflict=1
      fi
    elif [[ -n "$first" && -n "$second" ]]; then
      read -r ax ay <<<"$first"; read -r bx by <<<"$second"
      if (( (ax-bx)*(ax-bx) > 100 || (ay-by)*(ay-by) > 100 )); then conflict=1; fi
    fi
    if [[ "$mode" == settings-row && -z "$second" ]]; then conflict=1; fi
    if [[ -n "$first" && "$conflict" == 0 ]]; then
      printf '%s\n' "$first"
      return 0
    fi
    sleep .5
  done
  printf 'Missing or ambiguous fixed label: %s (%s)\n' "$label" "$region" >&2
  # Both independent modes and both regions, allowlisted labels and integer geometry only.
  for region in sidebar body; do
    for psm in 11 6; do
      recognize "$region" "$psm"
      diagnose "$region" "$psm"
    done
  done
  return 1
}
expect(){ locate "$@" >/dev/null; }
click(){
  local pos x y
  pos=$(locate "$1" "${2:-exact}")
  read -r x y <<<"$pos"
  if [[ "$route" == --settings-route ]]; then
    # A screenshot's window handle must still belong to the same live app,
    # remain viewable, and match the exact client dimensions before clicking.
    local info clients expected_width expected_height actual_width actual_height active_ids
    kill -0 "$app"; kill -0 "$wm"
    clients=$(wmctrl -lp)
    active_ids=$(awk -v pid="$app" -v id="$win" '$3==pid && tolower($1)==tolower(id) {print $1}' <<<"$clients")
    [[ "$active_ids" == "$win" ]] || { echo 'App window ownership changed before click.' >&2; return 1; }
    info=$(xwininfo -id "$win" 2>/dev/null)
    grep -q 'Map State: IsViewable' <<<"$info"
    read -r expected_width expected_height < <(identify -format '%w %h\n' "$base/client.png")
    actual_width=$(awk '$1=="Width:"{print $2}' <<<"$info")
    actual_height=$(awk '$1=="Height:"{print $2}' <<<"$info")
    [[ "$actual_width" == "$expected_width" && "$actual_height" == "$expected_height" ]]
    (( x >= 0 && x < actual_width && y >= 0 && y < actual_height ))
  fi
  xdotool mousemove --window "$win" "$x" "$y" click 1
  # Do not let the hover-expanded sidebar cover body labels after navigation.
  if [[ "${2:-exact}" == sidebar || "${2:-exact}" == settings-row ]]; then xdotool mousemove --window "$win" 800 500; fi
}
# In the credential-free build Host::Local selects profile 1 and enters Home directly.
# Cloud guest sign-in requires a configured server and is NOT exercised here.
# Reveal adaptive sidebar at its measured width (68 px), without selecting a control.
xdotool mousemove --window "$win" 30 180
if [[ "$route" == --settings-route ]]; then
  click 'Settings' settings-row
else
  expect 'Home' sidebar
  xdotool mousemove --window "$win" 800 500
  expect 'No content sources'
  expect 'Add an addon' phrase
  xdotool mousemove --window "$win" 30 180
  click 'Settings' sidebar
fi
# The search placeholder is a substantive positive state marker, not a
# clickable target; OCR merges the icon/neighbour into its line. Settings
# initially opens Look; the Account route requires an actual click on You.
expect 'Search settings...' phrase
click 'You' settings-category
expect 'Account and sync status'
expect 'Account'
click 'Account'
expect 'Account'
expect 'Not signed in'
expect 'Edit profile'
click 'Edit profile'
# Its back arrow can be read as part of the line.
expect 'Edit Profile' phrase
expect 'Choose an avatar'
# The page has no button to cancel. Escape leaves it as its arrow does, without saving.
xdotool key Escape
# After a key the row that opened it has the focus ring, inside which OCR reads nothing. A pointer that
# moves takes the ring away.
xdotool mousemove --window "$win" 800 700
expect 'Account'
expect 'Not signed in'
expect 'Edit profile'
# The Settings Account page is dismissed by Escape; verify real root body returns.
xdotool key Escape
xdotool mousemove --window "$win" 800 600
expect 'Search settings...' phrase
if [[ "$route" == --settings-route ]]; then
  # The focused route ends at the actual Settings root, not an assumed Home.
  expect 'Account and sync status'
else
  xdotool mousemove --window "$win" 30 180
  click 'Home' sidebar
  expect 'No content sources'
  expect 'Add an addon' phrase
fi
wmctrl -ic "$win"
for ((i=0;i<150;i++)); do
 if ! kill -0 "$app" 2>/dev/null; then wait "$app"; app=; if [[ "$route" == --settings-route ]]; then echo 'Focused production route: Settings → Account → Edit profile → Escape → Settings → clean WM close.'; else echo 'Production local-profile route: Home → Settings → Account → Edit profile → Escape → Settings → Home → clean WM close.'; fi; exit 0; fi
 sleep .1
done
echo 'App failed clean WM close' >&2; exit 1
