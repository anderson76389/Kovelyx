#!/bin/sh
smoke_pid=
smoke_running() {
    [ -n "$smoke_pid" ] &&
    [ "$(ps -p "$smoke_pid" -o ppid= 2>/dev/null | tr -d '[:space:]')" = "$$" ] &&
    case "$(ps -p "$smoke_pid" -o stat= 2>/dev/null | tr -d '[:space:]')" in ''|Z*) false;; *) true;; esac
}
smoke_stop() {
    [ -n "$smoke_pid" ] || return 0
    if smoke_running; then
        kill -TERM "$smoke_pid" 2>/dev/null || :
        sleep 1
        if smoke_running; then kill -KILL "$smoke_pid" 2>/dev/null || :; fi
    fi
    wait "$smoke_pid" 2>/dev/null || :
    smoke_pid=
}
smoke_spawn() {
    smoke_log=$1; shift
    "$@" >"$smoke_log.stdout" 2>"$smoke_log.stderr" &
    smoke_pid=$!
}
smoke_probe() {
    expected=$1; shift
    smoke_spawn "$@"
    for tick in 1 2 3 4 5 6 7 8; do
        smoke_running || break
        sleep 1
    done
    if smoke_running; then smoke_stop; echo 'Probe timed out' >&2; return 1; fi
    code=0
    wait "$smoke_pid" || code=$?
    smoke_pid=
    [ "$code" = "$expected" ] || { echo "Expected exit $expected, got $code" >&2; return 1; }
}
smoke_sqlite() {
    [ -f "$1" ] && [ ! -L "$1" ] &&
    [ "$(od -An -tx1 -N16 "$1" | tr -d '[:space:]')" = 53514c69746520666f726d6174203300 ]
}
smoke_observe() {
    seconds=$1; prefix=$2; db_root=$3; guard=$4; executable=$5
    "$guard" || return 1
    smoke_spawn "$prefix" "$executable"
    while [ "$seconds" -gt 0 ]; do
        sleep 1
        if ! "$guard" || ! smoke_running ||
            grep -Eiq 'Could not open Nuvio|panicked at|fatal runtime error' "$prefix.stderr"; then
            smoke_stop; echo 'Startup exited or failed supervision' >&2; return 1
        fi
        seconds=$((seconds - 1))
    done
    if [ -L "$db_root" ] || ! { smoke_sqlite "$db_root/nuvio.db" || smoke_sqlite "$db_root/account.db"; } || ! smoke_running; then
        smoke_stop; echo 'No fresh SQLite store or process exited' >&2; return 1
    fi
    smoke_stop
}
