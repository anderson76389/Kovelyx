#!/usr/bin/env bash
# Exercise real libmpv without a desktop, network request, audio device or account.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target
export NUVIO_TEST_CLIP="$PWD/target/gpui-test.mkv"
printf '1\n00:00:03,000 --> 00:00:08,000\nSubtitle test\n' > target/captions.srt
printf '1\n00:00:03,000 --> 00:00:08,000\nFrench fixture\n' > target/captions-fr.srt
printf '1\n00:00:03,000 --> 00:00:08,000\n[MUSIC]\nForced French fixture\n' > target/captions-fr-forced.srt
ffmpeg -v error -y -f lavfi -i testsrc2=size=480x270:rate=24 \
  -f lavfi -i sine=frequency=440 -f lavfi -i sine=frequency=880 -i target/captions.srt -i target/captions-fr.srt -i target/captions-fr-forced.srt \
  -map 0:v -map 1:a -map 2:a -map 3:s -map 4:s -map 5:s -t 20 -c:v mpeg4 -q:v 3 -c:a aac -c:s srt \
  -metadata:s:a:0 title="Audio 1" -metadata:s:a:0 language=eng \
  -metadata:s:a:1 title="Audio 2" -metadata:s:a:1 language=fra -metadata:s:s:0 language=eng -metadata:s:s:1 language=fra \
  -metadata:s:s:2 language=fra -disposition:s:2 forced \
  "$NUVIO_TEST_CLIP"
# A tiny local UHD fixture verifies the delivered frame, not just sizing math.
export NUVIO_TEST_UHD="$PWD/target/gpui-uhd.mkv"
ffmpeg -v error -y -f lavfi -i color=c=red:size=3840x2160:rate=2 \
  -t 2 -c:v ffv1 -threads 2 "$NUVIO_TEST_UHD"
cargo test --locked player::tests::real_ -- --ignored --nocapture --test-threads=1
