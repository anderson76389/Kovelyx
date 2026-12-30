#!/bin/bash
set -euo pipefail
# No accidental unisolated invocation; independently test all three socket families here.
python3 - <<'CHECK'
import socket,errno
for fam in (socket.AF_INET,socket.AF_INET6,socket.AF_UNIX):
    try:
        with socket.socket(fam,socket.SOCK_STREAM): pass
    except PermissionError as err:
        if err.errno!=errno.EPERM:raise SystemExit("Offline preflight failed.")
    else:raise SystemExit("Invoke capture_person.sh through deny_sockets.py first.")
CHECK
umask 077
work=$(cd "$(dirname "$0")" && pwd -P)
# Local, already verified inputs only. No downloads or private checkout required.
if (( $# != 4 )); then echo 'Usage: capture_person.sh OUTPUT_DIR VERIFIED_PUBLIC_DEB COMPILER_CACHE JLI_SHIM_C' >&2; exit 2; fi
out=$(realpath -e "$1"); deb=$(realpath -e "$2"); cache=$(realpath -e "$3"); shim=$(realpath -e "$4"); [[ -d "$out" ]]
for w in 1060 760; do for i in 63 79; do [[ ! -e "$out/person-$w-$i.png" ]] || { echo 'Fresh output directory required.' >&2; exit 2; }; done; done
printf '%s  %s\n' 438853428eb5cc4905b2bd7a54cac537811075477bedb607afaebd092e161eb5 "$shim" | sha256sum -c --status
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
mkdir "$root/home" "$root/tmp"
printf '%s  %s\n' f9ae4c005643722cb7a7e78a8bfcb00f1b30f46d0f74b8c6ac05df389d2e524c "$deb" | sha256sum -c --status
(cd "$cache" && sha256sum -c --status <<'SUMS'
cf97161430683fb9af96dc6a7017ffae1fe8737b80d12eee11f2fe3e76f8ded8  kotlin-compiler-embeddable.jar
e6fc101fd0b8592911de57f96a75b09e0b6158eaccbc71ddd6ca82e05e0386a2  kotlin-compose-compiler-plugin-embeddable.jar
eef72cf8f17e6d98d33e5b7c7e1cab31a1cf5fc34084dd5e563e7b1f3ef53435  kotlin-daemon-embeddable.jar
b4aac2a4686ffdc110602ce153e4a90ffd7f37fa86fcca9d3b3aa39c08f8c2fc  kotlin-reflect.jar
fc5a19df78be445d84e8352e0d01098a6a8181324aa50c6f7bf850338e81e1b4  kotlin-script-runtime.jar
d4f7ee71da708af4719dceb6d3200c8f9dc5146ea1a812cb628ed53c64196f96  kotlinx-coroutines-test-jvm.jar
SUMS
)
lib="$root/package/opt/nuvio/lib"; app="$lib/app"; rt="$lib/runtime"
dpkg-deb -x "$deb" "$root/package"
mkdir -p "$rt/bin"
cc "$shim" -L"$rt/lib" '-Wl,-rpath,$ORIGIN/../lib' -ljli -o "$rt/bin/java"
app_cp="$(IFS=:; p=("$app"/*.jar); echo "${p[*]}"):$cache/kotlinx-coroutines-test-jvm.jar"
cc_cp="$(IFS=:; p=("$cache"/kotlin-*.jar); echo "${p[*]}")"
iso="$root/home"; java="$rt/bin/java"
common=(env -i "PATH=/usr/bin:/bin" "HOME=$iso" "XDG_DATA_HOME=$iso/share" "XDG_STATE_HOME=$iso/state" "XDG_CONFIG_HOME=$iso/config" "XDG_CACHE_HOME=$iso/cache" "TMPDIR=$root/tmp" "LANG=C.UTF-8")
vm=(--enable-native-access=ALL-UNNAMED -Xmx1g -Djava.awt.headless=true "-Duser.home=$iso" "-Djava.io.tmpdir=$root/tmp" -Duser.language=en -Duser.country=US -Duser.timezone=UTC)
timeout 120 "${common[@]}" "$java" "${vm[@]}" -cp "$app_cp:$cc_cp" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -no-stdlib -no-reflect -jvm-target 25 -Xplugin="$cache/kotlin-compose-compiler-plugin-embeddable.jar" -cp "$app_cp" -d "$root/fixture.jar" "$work/PersonReference.kt"
timeout 70 "${common[@]}" "$java" "${vm[@]}" -Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort=1 -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=1 -cp "$app:$app_cp:$root/fixture.jar" PersonReferenceKt "$out"
