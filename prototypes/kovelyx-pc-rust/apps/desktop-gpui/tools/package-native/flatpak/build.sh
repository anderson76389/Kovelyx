#!/usr/bin/env bash
# Put the files of `package.py linux --format tree` into a Flatpak bundle. It installs and publishes nothing, but
# downloads the sources of the player, each by its hash. The runtime and SDK of the recipe have to be installed.
set -euo pipefail
export LC_ALL=C
if (( $# != 2 )); then
  echo "Usage: $0 TREE NEW-OUTPUT.flatpak" >&2
  exit 2
fi
here=$(cd -- "$(dirname -- "$0")" && pwd)
id=io.github.anderson76389.KovelyxEssai
tree=$(realpath -e -- "$1")
output=$(realpath -m -- "$2")
if [[ $output != *.flatpak || -e $output ]]; then
  echo "Choose a new .flatpak output path" >&2
  exit 2
fi
test "$(cat "$tree/usr/lib/kovelyx-essai/package")" = flatpak
work=$(mktemp -d "$(dirname -- "$output")/.nuvio-flatpak.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
cp "$here/$id.yml" "$work/"
cp -a "$tree/usr" "$work/payload"
cd "$work"
flatpak-builder --user --arch=x86_64 --disable-rofiles-fuse --force-clean --default-branch=beta \
  --state-dir="$work/state" --repo="$work/repo" "$work/build" "$id.yml"
# What was built has to be what was given.
for file in kovelyx-essai binaries/libnuvio_engine.so binaries/nuvio-usenet \
    audiosync-runtime/libonnxruntime.so audiosync-runtime/libsherpa-onnx-c-api.so; do
  cmp "$tree/usr/lib/kovelyx-essai/$file" "$work/build/files/lib/kovelyx-essai/$file"
done
flatpak build-bundle --arch=x86_64 --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo \
  "$work/repo" "$output" "$id" beta
sha256sum "$output"
