#!/usr/bin/env bash
# Real native route smoke without touching any installed app data. Run from any directory.
set -euo pipefail
cd "$(dirname "$0")/.."
base="$(mktemp -d "${TMPDIR:-/tmp}/nuvio-gpui-smoke.XXXXXXXX")"
export NUVIO_APP_SMOKE_DIR="$base" XDG_CONFIG_HOME="$base/config" XDG_CACHE_HOME="$base/cache"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME"
cat > "$base/chapters.txt" <<'CHAPTERS'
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
ffmpeg -v error -f lavfi -i testsrc2=size=160x90:rate=12 -i "$base/chapters.txt" \
  -map 0:v -map_chapters 1 -t 125 -c:v mpeg4 -q:v 6 -movflags +faststart "$base/clip.mp4"
cargo test --locked --features offscreen-fixtures real_desktop_ -- --ignored --test-threads=1
printf 'Screenshots and isolated application data: %s\n' "$base"
if [[ "${NUVIO_VERIFY_RELEASE_FRAMES:-0}" == 1 ]]; then
  # The suite just wrote these frames; archived native PNGs are not a substitute.
  "${NUVIO_VISUAL_PYTHON:-python3}" tools/reference-app/check-screen-matrix.py "$base" > "$base/release-screen-matrix.json" || {
    cat "$base/release-screen-matrix.json" >&2
    exit 1
  }
  printf 'Measured release-state report: %s/release-screen-matrix.json\n' "$base"
  "${NUVIO_VISUAL_PYTHON:-python3}" tools/reference-app/check-m11-screen-matrix.py "$base" > "$base/release-screen-m11.json" || {
    cat "$base/release-screen-m11.json" >&2
    exit 1
  }
  printf 'Measured M11 layout (with known ink differences): %s/release-screen-m11.json\n' "$base"
  "${NUVIO_VISUAL_PYTHON:-python3}" tools/reference-app/check-cw-actions-calibration.py \
    ../../docs/gpui/native-continue-watching-actions "$base" > "$base/release-screen-cw-actions.json" || {
    cat "$base/release-screen-cw-actions.json" >&2
    exit 1
  }
  printf 'Measured Continue Watching actions (strict edges and native onset): %s/release-screen-cw-actions.json\n' "$base"
  for state in default previous-marked all-marked first season-two season-previous-seasons-marked season-first-season; do
    "${NUVIO_VISUAL_PYTHON:-python3}" tools/reference-app/check-episode-watched.py \
      ../../docs/gpui/native-episode-watched-reference/release "$base" --state "$state" \
      > "$base/release-episode-watched-$state.json" || {
        cat "$base/release-episode-watched-$state.json" >&2
        exit 1
    }
  done
  printf 'Measured seven Episode and Season Watched states: %s/release-episode-watched-*.json\n' "$base"
  "${NUVIO_VISUAL_PYTHON:-python3}" tools/reference-app/check-hero-source-matrix.py \
    ../../docs/gpui/native-hero-source-picker/release "$base" --require-all > "$base/release-screen-hero-sources.json" || {
    cat "$base/release-screen-hero-sources.json" >&2
    exit 1
  }
  printf 'Measured all eight Hero Catalogs states (see passed_anchors/total_anchors): %s/release-screen-hero-sources.json\n' "$base"

  "${NUVIO_VISUAL_PYTHON:-python3}" tools/reference-app/compare-addon-delete.py \
    ../../docs/gpui/native-addon-delete-reference/release "$base" > "$base/release-screen-addon-delete.json" || {
    cat "$base/release-screen-addon-delete.json" >&2
    exit 1
  }
  printf 'Compared original Addons delete / cancel modal and dim restoration: %s/release-screen-addon-delete.json\n' "$base"

fi
