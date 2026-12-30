#!/usr/bin/env bash
# Run from apps/desktop-gpui. Keep desktop tests in their usual target directory.
set -euo pipefail
case "$PROFILE_NAME" in
  dist|release) ;;
  *) echo "Unsupported desktop build profile" >&2; exit 2 ;;
esac
test "$(rustc -vV | sed -n 's/^host: //p')" = "$TARGET"
python3 -B ../../tools/official-account/test_config.py
cargo fetch --locked --target "$TARGET"
export CARGO_TARGET_DIR="${RUNNER_TEMP:?}/desktop-target"
case "$ACCOUNT_MODE" in
  account) python3 -B ../../tools/official-account/build-official-account.py "$PROFILE_NAME" ;;
  local)
    unset SUPABASE_URL SUPABASE_ANON_KEY SUPABASE_FALLBACK_URL
    cargo build --frozen --profile "$PROFILE_NAME" --target "$TARGET" --bin nuvio-gpui
    ;;
  *) echo "Unsupported desktop account mode" >&2; exit 2 ;;
esac
bin="$CARGO_TARGET_DIR/$TARGET/$PROFILE_NAME/nuvio-gpui"
"$bin" --help
echo "PROGRAM=$bin" >> "$GITHUB_ENV"
