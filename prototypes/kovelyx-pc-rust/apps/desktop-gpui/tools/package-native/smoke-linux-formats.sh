#!/usr/bin/env bash
# Try the RPM, the AppImage and the Flatpak where they are meant to run: other distributions, in disposable
# containers or under a user's own Flatpak installation. Each has to answer and to find its player's libraries.
set -euo pipefail
if (( $# < 1 )); then
  echo "Usage: $0 PACKAGE.rpm|PACKAGE.AppImage|PACKAGE.flatpak ..." >&2
  exit 2
fi

in_container() { # IMAGE FILE COMMAND
  docker run --rm --volume "$2:/given/${2##*/}:ro" --env GIVEN="/given/${2##*/}" "$1" sh -euc "$quietly $3"
}

# What a package manager says is only of interest when it fails.
quietly='quietly() { "$@" > /tmp/log 2>&1 || { cat /tmp/log; exit 1; }; };'

# Starts nothing on a screen: it only asks the loader, as the starter of the AppImage prepares it.
libraries='
  cd /tmp && cp "$GIVEN" app && chmod +x app && ./app --appimage-extract > /dev/null
  ./squashfs-root/AppRun --help | grep "^kovelyx-essai"
  sed "s#^exec .*#for file in \"\$app\"/kovelyx-essai \"\$app\"/*.so* \"\$app\"/binaries/* \"\$app\"/audiosync-runtime/*; do ldd \"\$file\"; done#" \
    squashfs-root/AppRun > squashfs-root/look
  sh squashfs-root/look > found
  if grep "not found" found; then exit 1; fi
  echo "$(ls squashfs-root/usr/lib/kovelyx-essai/*.so* | wc -l) libraries in it, all of their own found"
'

for given in "$@"; do
  file=$(realpath -e -- "$given")
  case $file in
    *.rpm)
      for image in fedora:latest opensuse/tumbleweed:latest; do
        echo "== ${file##*/} on $image"
        case $image in
          fedora*) install='quietly dnf install -y "$GIVEN"' ;;
          *) install='quietly zypper --non-interactive --no-gpg-checks install --allow-unsigned-rpm --no-recommends "$GIVEN"' ;;
        esac
        in_container "$image" "$file" "$install"'
          kovelyx-essai --help | grep "^kovelyx-essai"
          for file in /usr/lib/kovelyx-essai/kovelyx-essai /usr/lib/kovelyx-essai/binaries/* /usr/lib/kovelyx-essai/audiosync-runtime/*; do
            if ldd "$file" | grep "not found"; then exit 1; fi
          done
          ldconfig -p | grep "libmpv.so.2"'
      done ;;
    *.AppImage)
      for image in fedora:latest archlinux:latest debian:13; do
        echo "== ${file##*/} on $image"
        prepare=
        case $image in
          # What every desktop has, and a container has not.
          fedora*) prepare='quietly dnf install -y libX11 libX11-xcb libxcb libwayland-client alsa-lib fontconfig freetype harfbuzz expat zlib mesa-libGL mesa-libEGL mesa-libgbm libdrm;' ;;
          arch*) prepare='quietly pacman -Syu --noconfirm libx11 libxcb wayland alsa-lib fontconfig freetype2 harfbuzz expat zlib libglvnd mesa libdrm;' ;;
          *) prepare='quietly apt-get update; quietly apt-get install -y --no-install-recommends libx11-6 libx11-xcb1 libxcb1 libwayland-client0 libasound2t64 libfontconfig1 libfreetype6 libharfbuzz0b libexpat1 zlib1g libgl1 libegl1 libgbm1 libdrm2 libstdc++6;' ;;
        esac
        in_container "$image" "$file" "$prepare $libraries"
      done ;;
    *.flatpak)
      echo "== ${file##*/}"
      flatpak install --user --noninteractive -y "$file"
      flatpak run --user --command=sh io.github.anderson76389.KovelyxEssai -euc '
        kovelyx-essai --help | grep "^kovelyx-essai"
        for file in /app/lib/libmpv.so.2 /app/lib/kovelyx-essai/kovelyx-essai; do
          if ldd "$file" | grep "not found"; then exit 1; fi
        done'
      flatpak uninstall --user --noninteractive -y io.github.anderson76389.KovelyxEssai ;;
    *) echo "Not a package that is tried here: $file" >&2; exit 2 ;;
  esac
done
echo "Every format answered."
