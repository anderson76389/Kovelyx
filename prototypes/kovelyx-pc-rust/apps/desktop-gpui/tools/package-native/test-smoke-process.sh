#!/bin/sh
set -eu
. "$(dirname "$0")/smoke-process.sh"
base="$(mktemp -d)"
trap 'smoke_stop; rm -rf "$base"' 0
export MOCK_DB="$base/nuvio.db" MODE=good
cat >"$base/fake" <<'STUB'
#!/bin/sh
case "${1:-}" in
 --help) echo 'nuvio-gpui --open-uri'; exit 0;;
 --bad) exit 2;;
esac
case "$MODE" in
 good) printf 'SQLite format 3\000fixture' >"$MOCK_DB";;
 early) exit 0;;
 fatal) echo 'Could not open Nuvio' >&2;;
esac
exec sleep 30
STUB
chmod 700 "$base/fake"
allow(){ :; }
deny(){ return 1; }
smoke_probe 0 "$base/help" "$base/fake" --help
smoke_probe 2 "$base/bad" "$base/fake" --bad
smoke_observe 1 "$base/good" "$base" allow "$base/fake"
rm "$MOCK_DB"
for mode in early fatal missing; do
    MODE=$mode
    if smoke_observe 1 "$base/$mode" "$base" allow "$base/fake"; then exit 1; fi
done
if smoke_observe 1 "$base/denied" "$base" deny "$base/fake"; then exit 1; fi
[ ! -e "$base/denied.stdout" ]
echo 'Portable supervision passed; no actual Windows/macOS startup tested.'
