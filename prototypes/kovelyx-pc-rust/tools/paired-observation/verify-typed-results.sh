#!/usr/bin/env bash
# Observe one additional genuine state after the existing trusted strict run.
set -euo pipefail
[[ "${GITHUB_ACTIONS:-}" == true && "${GITHUB_REPOSITORY:-}" == haaihond/NuvioDesktop-rs && "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]
: "${RUNNER_TEMP:?dedicated runner required}"
base=$(realpath -e "$RUNNER_TEMP")
repo=$(pwd -P)
[[ "$repo" == */apps/desktop-gpui && -f tools/reference-app/capture-linux.sh ]]
helper=$(cd "$(dirname "$0")" && pwd -P)
result="$base/nuvio-public-search-results.json"
printf '{"verified_observation":false,"strict_visual_gate":false,"reason":"no_completed_fixture"}\n' >"$result"
shopt -s nullglob
runs=("$base"/nuvio-paired.*)
[[ ${#runs[@]} == 1 && -d "${runs[0]}" && ! -L "${runs[0]}" ]]
scratch="${runs[0]}"
# Reuse only the fresh known run, in this job. Never inspect arbitrary screenshots.
status=$(python3 - "$base/nuvio-paired-receipt.json" <<'PY'
import json,sys
x=json.load(open(sys.argv[1]))["fixture_exit_codes"]
assert len(x)==3 and type(x[0]) is int and x[0]==0
print(x[0])
PY
)
deb="$scratch/Nuvio-Linux-x86_64-0.1.44-beta.deb"
printf '%s  %s\n' f9ae4c005643722cb7a7e78a8bfcb00f1b30f46d0f74b8c6ac05df389d2e524c "$deb" | sha256sum --check --status
mkdir -m 700 "$scratch/typed-original" "$scratch/typed-home" "$scratch/typed-tmp"
uid=$(id -u); gid=$(id -g)
sudo unshare --net -- /bin/bash -eu -o pipefail -c '
  ip link set lo up
  test "$(ip -o link show | wc -l)" -eq 1
  test -z "$(ip route show)"
  test -z "$(ip -6 route show default)"
  exec setpriv --reuid "$1" --regid "$2" --clear-groups --no-new-privs \
    env -i PATH="$3" HOME="$4/typed-home" TMPDIR="$4/typed-tmp" LANG=C.UTF-8 TZ=UTC \
    NUVIO_REFERENCE_CASES=search-results /bin/bash -eu -o pipefail -c '"'"'
      cd "$1"
      bash tools/reference-app/capture-linux.sh "$2/typed-original" "$3" "$2/compiler" >"$2/typed-reference.log" 2>&1
      NUVIO_FRESH_PUBLIC_SEARCH_REFERENCE="$2/typed-original/search-results.png" python3 -B "$4/test_observe_search_results.py"
      python3 -B "$4/observe-search-results.py" tools/reference-app "$2/typed-original" "$2/native" --native-fixture-exit "$5" >"$6"
    '"'"' -- "$5" "$4" "$6" "$7" "$8" "$9"
' -- "$uid" "$gid" "$PATH" "$scratch" "$repo" "$deb" "$helper" "$status" "$result"
