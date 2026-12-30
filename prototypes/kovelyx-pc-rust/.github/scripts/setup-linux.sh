#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
packages=(
  build-essential cmake clang libclang-dev pkg-config libssl-dev libsqlite3-dev
  libasound2-dev libudev-dev libdbus-1-dev libglib2.0-dev libfontconfig1-dev
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libx11-xcb-dev
  libxcb1-dev libxcb-xkb-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-randr0-dev
  libvulkan1 libvulkan-dev mesa-vulkan-drivers libmpv2 ffmpeg python3-pil iproute2 util-linux
)
case "$1" in
  build|login)
    packages+=(dbus-x11 xvfb xauth openbox wmctrl x11-utils xdotool imagemagick tesseract-ocr tesseract-ocr-eng)
    if [[ "$1" == build ]]; then
      packages+=(desktop-file-utils sway swaybg grim rpm patchelf zsync)
    fi ;;
  visual) packages+=(tesseract-ocr tesseract-ocr-eng) ;;
  services) packages+=(libgtk-3-dev) ;;
  package) packages+=(desktop-file-utils dbus-x11 xvfb xauth openbox x11-utils xdotool) ;;
  unit|quality|journeys) ;;
  *) echo "Unknown Linux setup: $1" >&2; exit 2 ;;
esac
sudo apt-get update
sudo apt-get install -y --no-install-recommends "${packages[@]}"
bash .github/scripts/setup-rust.sh
