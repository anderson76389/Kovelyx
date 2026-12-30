#!/usr/bin/env bash
# Drive the built binary on a private X display, never the user's desktop.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ! -x target/debug/nuvio-gpui ]]; then
    echo "Run cargo build --locked first." >&2
    exit 1
fi

export XDG_RUNTIME_DIR="$PWD/target/x11-runtime"
mkdir -p "$XDG_RUNTIME_DIR" target/hud
chmod 700 "$XDG_RUNTIME_DIR"
unset WAYLAND_DISPLAY
# A uniform midtone makes the foreground controls measurable on a real video frame.
ffmpeg -v error -y -f lavfi -i color=c=0x44505c:size=480x270:rate=24 -t 20 -c:v mpeg4 target/hud/gpui-test.mkv
xvfb-run -a -s '-screen 0 1600x980x24' dbus-run-session -- timeout 90s bash -eu -o pipefail <<'DISPLAY_TEST'
log=target/window-test.log
openbox >target/openbox.log 2>&1 &
wm=$!
until xprop -root _NET_SUPPORTING_WM_CHECK | grep -q 'window id'; do sleep .1; done
NUVIO_GPUI_DIAGNOSTICS=1 target/debug/nuvio-gpui target/hud/gpui-test.mkv >"$log" 2>&1 &
player=$!
cleanup() {
    if [[ $? -ne 0 ]]; then tail -30 "$log" >&2; fi
    kill "$player" "$wm" 2>/dev/null || true
}
trap cleanup EXIT
await_state() {
    until grep -Eq "$1" "$log"; do kill -0 "$player"; sleep .1; done
}
capture() {
    # Query the client area to exclude the window manager's title bar.
    sleep .8
    python3 - "$1" "$2" <<'PY'
import re
import subprocess
import sys
from PIL import ImageGrab

window, width = sys.argv[1:]
info = subprocess.check_output(["xwininfo", "-id", window], text=True)
x, y, w, h = (int(re.search(key + r":\s+(-?\d+)", info)[1]) for key in
              ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height"))
assert (w, h) == (int(width), int(width) * 9 // 16), (w, h)
ImageGrab.grab(bbox=(x, y, x + w, y + h), xdisplay="").save(f"target/hud/gpui-{w}.png")
PY
}

await_state 'First software frame'
main=$(xdotool search --sync --onlyvisible --name '^Kovelyx-Essai$' | head -1)
xdotool windowactivate --sync "$main" key space
await_state 'paused=true'
# Release seek bar at 1024 x 576 starts at (24,478) and is 976 pixels wide.
# The decoder can report a paused frame before GPUI paints the controls.
# Retry the same absolute seek until the player acknowledges it.
until grep -Eq '^position=50[0-9]{2} paused=true' "$log"; do
    kill -0 "$player"
    xdotool mousemove --window "$main" 268 483
    sleep .2
    xdotool click 1
    sleep .4
done
xdotool mousemove 3 3
capture "$main" 1024
xdotool key p
pip=$(xdotool search --sync --onlyvisible --name 'Picture-in-Picture' | head -1)
test "$pip" != "$main"
xdotool windowactivate --sync "$pip"
capture "$pip" 480
xdotool key p
until [[ $(xdotool getactivewindow) = "$main" ]]; do sleep .1; done
for w in 1440 768 640; do
    xdotool windowmove "$main" 24 48 windowsize --sync "$main" "$w" "$((w*9/16))"
    capture "$main" "$w"
done
xdotool key Right
await_state '^position=15[0-9]{3} paused=true'
xdotool key space
await_state '^position=1[5-9][0-9]{3} paused=false'
xdotool key Escape
await_state 'Renderer closed'
test "$(grep -c 'First software frame' "$log")" = 1
xdotool key Escape
wait "$player"
echo 'Verified X11 playback, pause, seek, picture-in-picture, resize, resume and shutdown.'
DISPLAY_TEST
