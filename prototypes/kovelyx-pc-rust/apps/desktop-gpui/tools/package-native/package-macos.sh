#!/usr/bin/env bash
# Package a program with everything that stage_macos_runtime.py fetched. What follows is given to package.py.
set -euo pipefail
if (( $# < 3 )); then
  echo "Usage: $0 PROGRAM RUNTIME NEW-OUTPUT [--bundle-only]" >&2
  exit 2
fi
here=$(cd -- "$(dirname -- "$0")" && pwd)
program=$1 runtime=$2 output=$3
shift 3
given=()
for library in "$runtime"/player/*.dylib; do
  given+=(--runtime "$library")
done
for library in "$runtime"/audiosync-runtime/*.dylib; do
  given+=(--speech-runtime "$library")
done
python3 "$here/package.py" macos --binary "$program" --output "$output" "${given[@]}" \
  --engine "$runtime/binaries/libnuvio_engine.dylib" --engine "$runtime/binaries/nuvio-usenet" \
  --runtime-license "$here/macos-runtime-notices.txt" --licenses "$runtime/licenses" "$@"
