#!/usr/bin/env bash
# Positive native journeys only. No fallback tests or raw output export.
set -euo pipefail
[[ "${GITHUB_ACTIONS:-}" == true && "${GITHUB_REPOSITORY:-}" == haaihond/NuvioDesktop-rs && "${RUNNER_OS:-}" == Linux ]]
[[ "$(id -u)" -ne 0 ]]
: "${RUNNER_TEMP:?dedicated runner scratch required}"
helper="$(cd "$(dirname "$0")" && pwd -P)"
native="$(pwd -P)"
[[ "$native" == */apps/desktop-gpui && -f Cargo.toml ]]
base="$(mktemp -d "$RUNNER_TEMP/nuvio-journeys.XXXXXXXX")"
base="$(cd "$base" && pwd -P)"
chmod 700 "$base"
mkdir -p "$base"/{home,config,cache,data,state,runtime,target,tmp}
chmod 700 "$base"/runtime
python3 -B "$helper/test_parser.py"
export CARGO_TARGET_DIR="$base/target"
export CARGO_BUILD_JOBS=3 CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
# Build/fetch of native locked dependencies is the only connected phase.
if ! cargo fetch --locked >"$base/fetch.log" 2>&1 || ! cargo test --frozen --features offscreen-fixtures --bin nuvio-gpui --no-run --message-format=json >"$base/cargo.jsonl" 2>"$base/build.log"; then
  echo '{"passed":false,"error":"native-locked-build-or-fetch-failed"}'
  exit 1
fi
binary="$(python3 -B "$helper/journeys.py" select "$base/cargo.jsonl" "$CARGO_TARGET_DIR")"
[[ -x "$binary" ]]
binary_sha="$(sha256sum "$binary" | awk '{print $1}')"
[[ "$binary_sha" =~ ^[0-9a-f]{64}$ ]]
uid="$(id -u)"; gid="$(id -g)"
# Net namespace setup only is privileged. Unprivileged test process has a sanitized,
# disposable home and no nonloopback network. Never relax the network isolation.
sudo unshare --net -- /bin/bash -euo pipefail -c '
  ip link set lo up
  test "$(ip -o link show | wc -l)" -eq 1
  ip -o link show | grep -q ": lo:"
  test -z "$(ip route show)"
  test -z "$(ip -6 route show default)"
  exec setpriv --reuid "$1" --regid "$2" --clear-groups --no-new-privs \
    env -i PATH=/usr/local/bin:/usr/bin:/bin HOME="$3/home" TMPDIR="$3/tmp" LANG=C.UTF-8 TZ=UTC \
    XDG_CONFIG_HOME="$3/config" XDG_CACHE_HOME="$3/cache" XDG_DATA_HOME="$3/data" XDG_STATE_HOME="$3/state" \
    XDG_RUNTIME_DIR="$3/runtime" NUVIO_APP_SMOKE_DIR="$3" \
    /bin/bash -euo pipefail -c '"'"'
      cd "$1"
      cat > "$2/chapters.txt" <<'"'"'CHAPTERS'"'"'
;FFMETADATA1
[CHAPTER]
TIMEBASE=1/1000
START=0
END=25000
title=Opening
[CHAPTER]
TIMEBASE=1/1000
START=25000
END=125000
title=Episode
CHAPTERS
      ffmpeg -v error -f lavfi -i testsrc2=size=160x90:rate=12 -i "$2/chapters.txt" \
        -map 0:v -map_chapters 1 -t 125 -c:v mpeg4 -q:v 6 -movflags +faststart "$2/clip.mp4" \
        >"$2/media.log" 2>&1
      python3 -B "$3/journeys.py" run "$4" "$2" "$5"
    '"'"' -- "$4" "$3" "$5" "$6" "$7"
' -- "$uid" "$gid" "$base" "$native" "$helper" "$binary" "$binary_sha"
