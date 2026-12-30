#!/usr/bin/env bash
# Linux x86_64. Compile only the harness, not a reconstruction of the release UI.
set -euo pipefail
tool="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
if (( $# < 1 || $# > 3 )); then
  echo "Usage: bash capture-linux.sh OUT [OFFICIAL-DEB [COMPILER-CACHE-DIR]]" >&2
  exit 2
fi
[[ "$(uname -s)-$(uname -m)" == Linux-x86_64 ]] || { echo "Requires Linux x86_64." >&2; exit 2; }
for c in cc curl dpkg-deb python3 sha256sum timeout; do command -v "$c" >/dev/null; done
mkdir -p -- "$1"
out="$(cd -- "$1" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
deb="${2:-$work/Nuvio-Linux-x86_64-0.1.44-beta.deb}"
cache="${3:-$work/compiler}"
base=https://repo.maven.apache.org/maven2/org/jetbrains
release_sha=f9ae4c005643722cb7a7e78a8bfcb00f1b30f46d0f74b8c6ac05df389d2e524c
if [[ ! -f "$deb" ]]; then
  curl -fsSL --retry 2 --max-time 180 https://github.com/NuvioMedia/NuvioDesktop/releases/download/0.1.44-beta/Nuvio-Linux-x86_64-0.1.44-beta.deb -o "$deb"
fi
printf '%s  %s\n' "$release_sha" "$deb" | sha256sum --check --status
mkdir -p -- "$cache" "$work/sandbox-home"
cache="$(cd -- "$cache" && pwd)"
while read -r sha name group version; do
  file="$cache/$name.jar"
  if [[ ! -f "$file" ]]; then
    curl -fsSL --retry 2 --max-time 180 "$base/$group/$name/$version/$name-$version.jar" -o "$work/dl.jar"
    printf '%s  %s\n' "$sha" "$work/dl.jar" | sha256sum --check --status
    mv -- "$work/dl.jar" "$file"
  fi
  printf '%s  %s\n' "$sha" "$file" | sha256sum --check --status
done <<'SUMS'
cf97161430683fb9af96dc6a7017ffae1fe8737b80d12eee11f2fe3e76f8ded8 kotlin-compiler-embeddable kotlin 2.4.20
e6fc101fd0b8592911de57f96a75b09e0b6158eaccbc71ddd6ca82e05e0386a2 kotlin-compose-compiler-plugin-embeddable kotlin 2.4.20
eef72cf8f17e6d98d33e5b7c7e1cab31a1cf5fc34084dd5e563e7b1f3ef53435 kotlin-daemon-embeddable kotlin 2.4.20
b4aac2a4686ffdc110602ce153e4a90ffd7f37fa86fcca9d3b3aa39c08f8c2fc kotlin-reflect kotlin 2.4.20
fc5a19df78be445d84e8352e0d01098a6a8181324aa50c6f7bf850338e81e1b4 kotlin-script-runtime kotlin 2.4.20
d4f7ee71da708af4719dceb6d3200c8f9dc5146ea1a812cb628ed53c64196f96 kotlinx-coroutines-test-jvm kotlinx 1.11.0
SUMS
dpkg-deb -x "$deb" "$work/release"
lib="$work/release/opt/nuvio/lib"
app="$lib/app"
runtime="$lib/runtime"
java="$runtime/bin/java"
mkdir -p -- "$runtime/bin"
# The package launches Java through jpackage and omits the standard java executable.
cc "$tool/java.c" -L"$runtime/lib" '-Wl,-rpath,$ORIGIN/../lib' -ljli -o "$java"
app_cp="$(IFS=:; p=("$app"/*.jar); echo "${p[*]}"):$cache/kotlinx-coroutines-test-jvm.jar"
compiler_cp="$(IFS=:; p=("$cache"/kotlin-*.jar); echo "${p[*]}")"
default_modes=(shell profiles home settings-576 settings-860 settings-split details details-tall details-menu streams addons search library)
if [[ -n "${NUVIO_REFERENCE_CASES:-}" ]]; then
  [[ "$NUVIO_REFERENCE_CASES" =~ ^[a-z0-9-]+(,[a-z0-9-]+)*$ ]] || exit 2
  IFS=, read -ra modes <<< "$NUVIO_REFERENCE_CASES"
else
  modes=("${default_modes[@]}")
fi

# Absolute paths preserve the compiler/release separation even with a clean environment.
iso="$work/sandbox-home"
common=(env -i "PATH=$PATH" "HOME=$iso" "XDG_DATA_HOME=$iso/share" "XDG_STATE_HOME=$iso/state" "XDG_CONFIG_HOME=$iso/config" "XDG_CACHE_HOME=$iso/cache" "TMPDIR=$work" "LANG=C.UTF-8")
headless=(--enable-native-access=ALL-UNNAMED -Djava.awt.headless=true "-Duser.home=$iso" "-Djava.io.tmpdir=$work" -Duser.language=en -Duser.country=US -Duser.timezone=UTC)
timeout 120s "${common[@]}" "$java" "${headless[@]}" -cp "$app_cp:$compiler_cp" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
  -no-stdlib -no-reflect -jvm-target 25 -Xplugin="$cache/kotlin-compose-compiler-plugin-embeddable.jar" \
  -cp "$app_cp" -d "$work/fixture.jar" "$tool/Reference.kt" "$tool/AuthReference.kt" "$tool/ContinueWatchingReference.kt" "$tool/NavigationReference.kt" "$tool/SeriesReference.kt"
timeout 150s "${common[@]}" "$java" "${headless[@]}" -Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort=1 \
  -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=1 -cp "$app:$app_cp:$work/fixture.jar" ReferenceKt "$out" "$work" "${modes[@]}"
# Catch a late startup reset, undecoded poster or unactivated overflow in these specific modes.
PYTHONDONTWRITEBYTECODE=1 python3 - "$out" "${modes[@]}" <<'PYVERIFY'
from PIL import Image
from pathlib import Path
import sys
root = Path(sys.argv[1])
for mode in sys.argv[2:]:
    if mode in ("hero-sources-wide","hero-sources-narrow"):
        expected=(1100,860) if mode.endswith("wide") else (1024,576)
        for phase in ("collapsed","capped","replaced","cleared","selected-home"):
            with Image.open(root / f"{mode}-{phase}.png") as image:
                assert image.size == expected
        readback=(root / f"{mode}-readback.txt").read_text()
        assert "cleared selected=[] homeHero=[]" in readback
        assert "after-reload selected=[second, third]" in readback
        continue
    with Image.open(root / (mode + ".png")) as image:
        if mode == "home":
            assert image.size == (1024, 576)
            assert image.convert("RGB").getpixel((800, 200)) == (82, 151, 196), "Home fixture poster did not load"
        if mode in ("series-season-one", "series-season-two"):
            image = image.convert("RGB")
            assert image.size == (1024 if mode.endswith("one") else 720, 576)
            assert image.getpixel((85, 178)) == (82, 151, 196), "Series fixture thumbnail failed"
            if mode.endswith("one"):
                assert min(image.getpixel((60, 375))) > 210, "Series fixture progress is missing"
            else:
                r, g, b = image.getpixel((570, 185))
                assert r > g + 3 and r > b + 5, "Upcoming episode badge did not render"
        if mode == "home-hover":
            assert image.size == (1024, 576)
            with Image.open(root / "home-hover-before.png") as baseline:
                assert baseline.size == image.size
                assert baseline.convert("RGB").getpixel((50, 64)) != (82, 151, 196)
            pixel = image.convert("RGB").getpixel((50, 64))
            assert pixel[1] > 125 and pixel[2] > 165, "Release hover artwork did not paint outside the anchor"
            assert min(image.convert("RGB").getpixel((256, 338))) > 235, "Release hover CTA did not paint"
        if mode == "search-results":
            assert image.size == (1024, 576)
            assert image.convert("RGB").getpixel((120, 250)) == (82, 151, 196), "typed Search result did not paint"
        if mode == "profiles-hover":
            assert image.size == (1024, 576)
            colors = []
            for phase in ("idle", "256ms", "end"):
                with Image.open(root / ("profiles-hover-" + phase + ".png")) as frame:
                    assert frame.size == image.size
                    colors.append(frame.convert("RGB").getpixel((140, 96)))
            idle, mid, hovered = colors
            assert idle[1] < mid[1] < hovered[1], "the second profile tint did not settle"
            assert (root / "profiles-hover-idle.png").read_bytes() == (root / "profiles-hover.png").read_bytes(), "profile hover exit did not restore the idle state"
        if mode.startswith("cw-actions-"):
            assert image.size == (1024, 576)
            rgb = image.convert("RGB")
            if mode.endswith("-zoom"):
                assert rgb.getpixel((500, 35)) == (82, 151, 196), "lifted action poster did not paint"
                assert rgb.getpixel((560, 353)) == (26, 26, 26), "zoom action menu did not paint"
            else:
                assert rgb.getpixel((240, 200)) == (82, 151, 196), "action sheet thumbnail did not paint"
                assert rgb.getpixel((512, 544)) == (26, 26, 26), "action sheet panel did not paint"
        if mode == "details-menu":
            assert image.size == (1024, 860)
            assert image.convert("RGB").getpixel((504, 590)) == (245, 247, 248), "Details overflow did not open"
PYVERIFY
PYTHONDONTWRITEBYTECODE=1 python3 "$tool/verify-m11-release.py" "$out" "${modes[@]}"
(
  cd -- "$out"
  files=()
  for mode in "${modes[@]}"; do
    if [[ "$mode" == hero-sources-wide || "$mode" == hero-sources-narrow ]]; then
      files+=("$mode-collapsed.png" "$mode-capped.png" "$mode-replaced.png" "$mode-cleared.png" "$mode-selected-home.png" "$mode-readback.txt")
      continue
    fi
    files+=("$mode.png")
    if [[ "$mode" == addons-delete ]]; then
      files+=(addons-delete-before.png addons-delete-open.png addons-delete-dismissed.png)
    fi
    if [[ "$mode" == startup-wait ]]; then
      files+=(startup-wait-128ms.png startup-wait-832ms.png)
    fi
    if [[ "$mode" == profiles-hover ]]; then
      files+=(profiles-hover-idle.png profiles-hover-256ms.png profiles-hover-end.png)
    fi
    if [[ "$mode" == home-hover ]]; then
      files+=(home-hover-before.png home-hover-anchor.txt home-hover-style.txt)
    fi
  done
  sha256sum -- "${files[@]}" > SHA256SUMS
)
