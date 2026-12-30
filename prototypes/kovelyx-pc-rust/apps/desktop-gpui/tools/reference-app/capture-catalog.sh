#!/usr/bin/env bash
# Capture the original packaged CatalogScreen without using any live service.
set -euo pipefail
tool="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
if (( $# != 3 )); then
  echo "Usage: bash capture-catalog.sh OUT OFFICIAL-0.1.44-beta-DEB PINNED-COMPILER-CACHE" >&2
  exit 2
fi
[[ "$(uname -s)-$(uname -m)" == Linux-x86_64 ]] || { echo "Requires Linux x86_64." >&2; exit 2; }
mkdir -p -- "$1"
out="$(cd -- "$1" && pwd)"
deb="$(realpath -- "$2")"
cache="$(cd -- "$3" && pwd)"
sha=f9ae4c005643722cb7a7e78a8bfcb00f1b30f46d0f74b8c6ac05df389d2e524c
printf '%s  %s\n' "$sha" "$deb" | sha256sum --check --status
while read -r sha name; do
  printf '%s  %s\n' "$sha" "$cache/$name.jar" | sha256sum --check --status
done <<'SUMS'
cf97161430683fb9af96dc6a7017ffae1fe8737b80d12eee11f2fe3e76f8ded8 kotlin-compiler-embeddable
e6fc101fd0b8592911de57f96a75b09e0b6158eaccbc71ddd6ca82e05e0386a2 kotlin-compose-compiler-plugin-embeddable
eef72cf8f17e6d98d33e5b7c7e1cab31a1cf5fc34084dd5e563e7b1f3ef53435 kotlin-daemon-embeddable
b4aac2a4686ffdc110602ce153e4a90ffd7f37fa86fcca9d3b3aa39c08f8c2fc kotlin-reflect
fc5a19df78be445d84e8352e0d01098a6a8181324aa50c6f7bf850338e81e1b4 kotlin-script-runtime
d4f7ee71da708af4719dceb6d3200c8f9dc5146ea1a812cb628ed53c64196f96 kotlinx-coroutines-test-jvm
SUMS
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
dpkg-deb -x "$deb" "$work/release"
lib="$work/release/opt/nuvio/lib"
app="$lib/app"
runtime="$lib/runtime"
java="$runtime/bin/java"
mkdir -p -- "$runtime/bin" "$work/sandbox-home"
cc "$tool/java.c" -L"$runtime/lib" '-Wl,-rpath,$ORIGIN/../lib' -ljli -o "$java"
app_cp="$(IFS=:; p=("$app"/*.jar); echo "${p[*]}"):$cache/kotlinx-coroutines-test-jvm.jar"
compiler_cp="$(IFS=:; p=("$cache"/kotlin-{compiler-embeddable,compose-compiler-plugin-embeddable,daemon-embeddable,reflect,script-runtime}.jar); echo "${p[*]}")"
iso="$work/sandbox-home"
common=(env -i "PATH=$PATH" "HOME=$iso" "XDG_DATA_HOME=$iso/share" "XDG_STATE_HOME=$iso/state" "XDG_CONFIG_HOME=$iso/config" "XDG_CACHE_HOME=$iso/cache" "TMPDIR=$work" "LANG=C.UTF-8")
headless=(--enable-native-access=ALL-UNNAMED -Djava.awt.headless=true "-Duser.home=$iso" "-Djava.io.tmpdir=$work" -Duser.language=en -Duser.country=US -Duser.timezone=UTC)
timeout 120s "${common[@]}" "$java" "${headless[@]}" -cp "$app_cp:$compiler_cp" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
  -no-stdlib -no-reflect -jvm-target 25 -Xplugin="$cache/kotlin-compose-compiler-plugin-embeddable.jar" \
  -cp "$app_cp" -d "$work/catalog.jar" "$tool/CatalogReference.kt"
timeout 120s "${common[@]}" "$java" "${headless[@]}" -Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort=1 \
  -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=1 -cp "$app:$app_cp:$work/catalog.jar" CatalogReferenceKt "$out"
