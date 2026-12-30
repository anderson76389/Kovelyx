#!/usr/bin/env bash
# Run one desktop check per fresh network namespace, with no external interfaces.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
binary=$(realpath -e -- "$2")
test -x "$binary"
smoke="$root/tools/desktop-smoke"
screen=1600x1000x24
case "$1" in
  login) check=("$root/tools/synthetic-login/verify-synthetic-login-x11.sh" "$binary") ;;
  startup) screen=1280x800x24; check=("$root/apps/desktop-gpui/tools/verify-x11-local.sh" "$binary") ;;
  profile) check=("$smoke/verify-local-profile-x11.sh" "$binary") ;;
  settings) check=("$smoke/verify-local-profile-x11.sh" "$binary" --settings-route) ;;
  player) screen=1600x980x24; check=("$smoke/verify-x11-player-flow.sh" "$binary" "$3") ;;
  wayland) screen=; check=("$smoke/verify-startup-wayland.sh" "$binary" "${3:-local}") ;;
  *) echo "Unknown smoke check: $1" >&2; exit 2 ;;
esac
display=()
if [[ -n "$screen" ]]; then
  display=(xvfb-run -a -s "-screen 0 $screen -nolisten tcp")
fi
uid=$(id -u)
gid=$(id -g)
test "$uid" -ne 0
sudo unshare --net -- /bin/bash -euo pipefail -c '
  ip link set lo up
  test "$(ip -o link show | wc -l)" -eq 1
  ip -o link show | grep -q ": lo:"
  test -z "$(ip route show)"
  test -z "$(ip -6 route show default)"
  uid=$1; gid=$2; scratch=$3; shift 3
  exec setpriv --reuid "$uid" --regid "$gid" --clear-groups --no-new-privs \
    env -i PATH=/usr/local/bin:/usr/bin:/bin LC_ALL=C.UTF-8 RUNNER_TEMP="$scratch" HOME="$scratch" "$@"
' -- "$uid" "$gid" "${RUNNER_TEMP:?}" "${display[@]}" dbus-run-session -- bash "${check[@]}"
