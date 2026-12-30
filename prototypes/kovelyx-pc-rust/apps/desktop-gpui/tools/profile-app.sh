#!/usr/bin/env bash
# Requires the same Linux headless Vulkan/fonts as tools/verify-desktop.sh, but no real data or media.
set -euo pipefail
cd "$(dirname "$0")/.."
base="$(mktemp -d "${TMPDIR:-/tmp}/nuvio-app-profile.XXXXXXXX")"
export NUVIO_PROFILE_CLK_TCK="$(getconf CLK_TCK)"
isolated() {
  export NUVIO_APP_SMOKE_DIR="$1" XDG_CONFIG_HOME="$1/config" XDG_CACHE_HOME="$1/cache"
  export XDG_DATA_HOME="$1/data" XDG_STATE_HOME="$1/state"
  mkdir -p "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME"
}
case "${1:-}" in
  "")
    export NUVIO_PROFILE_CYCLES="${NUVIO_PROFILE_CYCLES:-30}"
    runs="${NUVIO_PROFILE_RUNS:-3}"
    [[ "$NUVIO_PROFILE_CYCLES" =~ ^[1-9][0-9]{0,2}$ ]] && (( NUVIO_PROFILE_CYCLES <= 200 )) || { echo "cycle count must be 1..200" >&2; exit 2; }
    [[ "$runs" =~ ^([1-9]|10)$ ]] || { echo "runs must be 1..10 per case" >&2; exit 2; }
    printf 'Isolated app profile output: %s\n' "$base"
    for (( run=1; run<=runs; run++ )); do
      # Separate process per launch eliminates prior GUI allocator/atlas state; no kernel cache flush.
      for case_name in fresh-empty seeded; do
        export NUVIO_PROFILE_CASE="$case_name"
        isolated "$base/$case_name-$run"
        if [[ -n "${NUVIO_GPUI_TEST_BIN:-}" ]]; then
          timeout 300s "$NUVIO_GPUI_TEST_BIN" profile_native_application_navigation --ignored --test-threads=1
        else
          cargo test --offline --locked --features offscreen-fixtures profile_native_application_navigation -- --ignored --test-threads=1
        fi
        test -s "$NUVIO_APP_SMOKE_DIR/navigation-performance.json"
      done
    done
    python3 tools/report-app-profile.py "$base" > "$base/summary.json"
    printf 'Navigation process reports and summary: %s\n' "$base/summary.json"
    ;;
  --playback)
    isolated "$base"
    ffmpeg -v error -f lavfi -i testsrc2=size=480x270:rate=24 -t 8 -c:v mpeg4 -q:v 6 "$base/clip.mp4"
    cargo test --locked --features offscreen-fixtures profile_native_playback_lifecycles -- --ignored --test-threads=1
    printf 'Playback frame lifetime and process samples: %s/playback-lifecycles.json\n' "$base"
    ;;
  *) printf 'usage: %s [--playback]\n' "$0" >&2; exit 2 ;;
esac
printf 'Host process CPU clock ticks per second: %s\n' "$NUVIO_PROFILE_CLK_TCK"
