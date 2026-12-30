#!/bin/sh
set -eu
umask 077
refuse() { echo "Refusing: $*" >&2; exit 2; }
[ "$#" -eq 3 ] || refuse 'usage: smoke-macos.sh ABSOLUTE_APP TEST_ACCOUNT --disposable-offline'
[ "$(uname -s)" = Darwin ] || refuse 'macOS is required'
[ "$3" = --disposable-offline ] || refuse 'confirm an offline disposable OS account'
account=$2
printf '%s\n' "$account" | grep -Eq '^nuvio-smoke-[a-z0-9]{1,6}$' || refuse 'use a dedicated nuvio-smoke-* account'
[ "$(id -un)" = "$account" ] && [ "$(id -u)" -ge 501 ] &&
[ "$(stat -f %Su /dev/console)" = "$account" ] || refuse 'use the matching local console account'
case " $(id -Gn) " in *" admin "*) refuse 'use a non-admin account';; esac
home="/Users/$account"
[ "${HOME:-}" = "$home" ] && [ "$(/usr/bin/dscl . -read "/Users/$account" NFSHomeDirectory)" = "NFSHomeDirectory: $home" ] || refuse 'unexpected account home'
data="$home/Library/Application Support"
cache="$home/Library/Caches"
for p in /Users "$home" "$home/Library" "$home/Library/Keychains" "$data" "$cache"; do
    [ -d "$p" ] && [ ! -L "$p" ] || refuse 'redirected or missing directory'
done
for p in "$home" "$data" "$cache"; do
    [ "$(stat -f %Su "$p")" = "$account" ] || refuse 'unexpected directory owner'
done
fresh() {
    for p in "$data" "$cache"; do
        for n in Kovelyx-Essai Nuvio nuvio; do
            [ ! -e "$p/$n" ] && [ ! -L "$p/$n" ] || refuse 'existing app data; revert the disposable snapshot'
        done
    done
}
fresh
keychain="$home/Library/Keychains/login.keychain-db"
[ -f "$keychain" ] && [ ! -L "$keychain" ] && [ "$(stat -f %Su "$keychain")" = "$account" ] || refuse 'test-owned login Keychain required'
for operation in list-keychains default-keychain; do
    listed="$(/usr/bin/security "$operation" -d user)" || refuse 'cannot inspect private Keychain paths'
    [ "$(printf '%s\n' "$listed" | sed 's/^[[:space:]]*"//;s/"$//')" = "$keychain" ] || refuse 'unexpected or shared Keychain'
done
offline() {
    ips="$(/sbin/ifconfig -a)" && [ -n "$ips" ] &&
    printf '%s\n' "$ips" | awk '/^[^[:space:]]/{device=$1;sub(/:$/,"",device)} /^[[:space:]]+inet6?[[:space:]]/&&device!="lo0"{bad=1} END{exit bad?1:0}'
}
offline || refuse 'disconnect non-loopback networking'
case "$1" in /*.app) ;; *) refuse 'supply an absolute installed .app';; esac
for p in "$1" "$1/Contents" "$1/Contents/MacOS" "$1/Contents/Info.plist" "$1/Contents/MacOS/Kovelyx-Essai"; do
    [ -e "$p" ] && [ ! -L "$p" ] || refuse 'invalid app bundle'
done
bin="$1/Contents/MacOS/Kovelyx-Essai"
[ -x "$bin" ] && [ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1/Contents/Info.plist")" = io.github.anderson76389.KovelyxEssai ] || refuse 'expected native GPUI bundle'
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleDisplayName' "$1/Contents/Info.plist")" = Kovelyx-Essai ] || refuse 'unexpected bundle name'
evidence="$(mktemp -d "$home/nuvio-gpui-smoke.XXXXXXXX")"
echo "Local evidence: $evidence"
. "$(dirname "$0")/smoke-process.sh"
trap 'smoke_stop' 0
trap 'exit 130' INT
trap 'exit 143' TERM
unset NUVIO_LIBMPV_PATH NUVIO_GPUI_DIAGNOSTICS NUVIO_USENET_ENGINE NUVIO_TORRENT_ENGINE
smoke_probe 0 "$evidence/help" "$bin" --help
grep -q '^kovelyx-essai ' "$evidence/help.stdout"
grep -q -- '--open-uri' "$evidence/help.stdout"
smoke_probe 2 "$evidence/invalid-option" "$bin" --unsupported-smoke-option
fresh
smoke_observe 12 "$evidence/startup" "$data/Kovelyx-Essai" offline "$bin"
{ shasum -a 256 "$bin"; uname -sm; sw_vers -productVersion; printf 'help=passed\ninvalid_option=passed\nprocess_startup=passed\nfresh_sqlite=passed\nvisual_window=not_tested\ndecoded_frame=not_tested\nhardware_decode=not_tested\ninstaller_state=not_tested\n'; } >"$evidence/result.txt"
cat "$evidence/result.txt"
