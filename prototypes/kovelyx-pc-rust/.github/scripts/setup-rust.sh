#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^channel = "\([0-9.]*\)"$/\1/p' apps/desktop-gpui/rust-toolchain.toml)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
rustup toolchain install "$version" --profile minimal --component rustfmt,clippy
rustc "+$version" -vV
echo "RUSTUP_TOOLCHAIN=$version" >> "$GITHUB_ENV"
