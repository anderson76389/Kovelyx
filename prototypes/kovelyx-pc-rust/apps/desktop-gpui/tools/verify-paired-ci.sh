#!/usr/bin/env bash
# Run only from a new trusted checkout on a disposable Linux runner.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${RUNNER_TEMP:?Use a disposable CI runner}"
repo="$PWD"
case "$RUNNER_TEMP" in /*) ;; *) exit 2;; esac
scratch="$(mktemp -d "$RUNNER_TEMP/nuvio-paired.XXXXXXXX")"
receipt="$RUNNER_TEMP/nuvio-paired-receipt.json"
# Fail-closed even if an earlier stage fails before the final receipt exists.
printf '{"passed":false,"states":{},"fixture_exit_codes":[-1,-1,-1]}\n' > "$receipt"
mkdir -p "$scratch"/{reference,compiler,tmp,native,home}
mkdir -p "$scratch/native"/{config,cache,data,state,runtime}
chmod 700 "$scratch/native/runtime"
deb="$scratch/Nuvio-Linux-x86_64-0.1.44-beta.deb"
# Receive official bytes before isolation. No release binary is executed yet.
curl -fsSL --retry 2 --max-time 180 https://github.com/NuvioMedia/NuvioDesktop/releases/download/0.1.44-beta/Nuvio-Linux-x86_64-0.1.44-beta.deb -o "$deb"
printf '%s  %s\n' f9ae4c005643722cb7a7e78a8bfcb00f1b30f46d0f74b8c6ac05df389d2e524c "$deb" | sha256sum --check
while read -r sha name group version; do
  file="$scratch/compiler/$name.jar"
  curl -fsSL --retry 2 --max-time 180 "https://repo.maven.apache.org/maven2/org/jetbrains/$group/$name/$version/$name-$version.jar" -o "$file"
  printf '%s  %s\n' "$sha" "$file" | sha256sum --check
done <<'SUMS'
cf97161430683fb9af96dc6a7017ffae1fe8737b80d12eee11f2fe3e76f8ded8 kotlin-compiler-embeddable kotlin 2.4.20
e6fc101fd0b8592911de57f96a75b09e0b6158eaccbc71ddd6ca82e05e0386a2 kotlin-compose-compiler-plugin-embeddable kotlin 2.4.20
eef72cf8f17e6d98d33e5b7c7e1cab31a1cf5fc34084dd5e563e7b1f3ef53435 kotlin-daemon-embeddable kotlin 2.4.20
b4aac2a4686ffdc110602ce153e4a90ffd7f37fa86fcca9d3b3aa39c08f8c2fc kotlin-reflect kotlin 2.4.20
fc5a19df78be445d84e8352e0d01098a6a8181324aa50c6f7bf850338e81e1b4 kotlin-script-runtime kotlin 2.4.20
d4f7ee71da708af4719dceb6d3200c8f9dc5146ea1a812cb628ed53c64196f96 kotlinx-coroutines-test-jvm kotlinx 1.11.0
SUMS
cargo fetch --locked
cargo test --frozen --features offscreen-fixtures --no-run
# Test process inherits no production environment or credentials. All network
# except loopback unavailable inside fresh kernel namespace; no weaker fallback.
uid="$(id -u)"
gid="$(id -g)"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"
sudo unshare --net -- /bin/bash -eu -o pipefail -c '
  ip link set lo up
  # Only loopback must exist; fail rather than proceed if not isolated.
  test "$(ip -o link show | wc -l)" -eq 1
  ip -o link show | grep -q ": lo:"
  test -z "$(ip route show)"
  test -z "$(ip -6 route show default)"
  exec setpriv --reuid "$1" --regid "$2" --clear-groups --no-new-privs \
    env -i PATH="$3" HOME="$4/home" TMPDIR="$4/tmp" LANG=C.UTF-8 TZ=UTC \
    XDG_CONFIG_HOME="$4/native/config" XDG_CACHE_HOME="$4/native/cache" \
    XDG_DATA_HOME="$4/native/data" XDG_STATE_HOME="$4/native/state" \
    XDG_RUNTIME_DIR="$4/native/runtime" NUVIO_APP_SMOKE_DIR="$4/native" \
    CARGO_HOME="$5" RUSTUP_HOME="$6" \
    /bin/bash -eu -o pipefail -c '"'"'
      cd "$1"
      export NUVIO_REFERENCE_CASES=search-no-results
      bash tools/reference-app/capture-linux.sh "$2/reference" "$3" "$2/compiler" >"$2/reference.log" 2>&1
      # Real independently generated run marker required by the existing verifier.
      ffmpeg -v error -f lavfi -i testsrc2=size=160x90:rate=12 -t 1 -c:v mpeg4 "$2/native/clip.mp4"
      first=0; second=0
      cargo test --frozen --features offscreen-fixtures real_desktop_search_and_addon_management -- --ignored --test-threads=1 >"$2/native-search.log" 2>&1 || first=$?
      # Launch now goes directly to the destination. Check activation and recovery
      # in the production entrypoint instead of comparing splash animation frames.
      cargo test --frozen --features offscreen-fixtures --bin nuvio-gpui -- desktop::startup_fixture:: --include-ignored --test-threads=1 >"$2/native-startup.log" 2>&1 || second=$?
      test -s "$2/native/default-argv-local-home-native.png" || second=1
      comparison=0
      python3 tools/reference-app/check-paired-ci.py tools/reference-app "$2/reference" "$2/native" >"$2/metrics.json" || comparison=$?
      python3 - "$2/metrics.json" "$4" "$first" "$second" "$comparison" <<'"'"'PY'"'"'
import json, sys
from pathlib import Path
src, dst, *status = sys.argv[1:]
try:
    metrics = json.loads(Path(src).read_text())
except (OSError, ValueError):
    metrics = {"passed": False, "states": {}}
metrics["fixture_exit_codes"] = [int(x) for x in status]
metrics["passed"] = metrics.get("passed") is True and not any(metrics["fixture_exit_codes"])
Path(dst).write_text(json.dumps(metrics, indent=2) + "\n")
sys.exit(0 if metrics["passed"] else 1)
PY
    '"'"' -- "$7" "$4" "$8" "$9"
' -- "$uid" "$gid" "$PATH" "$scratch" "$cargo_home" "$rustup_home" "$repo" "$deb" "$receipt"
