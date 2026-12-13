#!/bin/sh
# Native myos entry point. Only the snapshot and S3 tools live in Alpine.
set -eu
umask 077
app=${MYSYNC_APP:-/data/mysync}
data=${MYSYNC_HOME:-"$app/data"}
root=${ALPINE_ROOT:-/data/alpine}

run_alpine() {
    linux --root "$root" sh /etc/mysync/run-backup.sh "$@"
}

case "$#:${1:-}" in
    1:--list|3:--restore) run_alpine "$@"; exit ;;
    0:|1:--audit) ;;
    *) echo "usage: sh backup.sh [--audit | --list | --restore ID NEW_ALPINE_DIRECTORY]" >&2; exit 2 ;;
esac

. "$data/env"
: "${MYSYNC_OBJECTS_REMOTE:?set the primary S3 remote in the server env}"
export MYSYNC_OBJECTS_REMOTE
# A unique private directory keeps concurrent runs from sharing a database.
work=$(linux --root "$root" mktemp -d /etc/mysync/stage.XXXXXXXX)
case "$work" in /etc/mysync/stage.????????) ;; *) exit 1 ;; esac
db="$root$work/mysync.sqlite"
cleanup() {
    rm -f "$db" "$db.part"
    rmdir "$root$work"
}
trap cleanup EXIT
MYSYNC_DATA=${MYSYNC_DATA:-"$data/mysync.sqlite"} "$app/mysync" backup "$db"
run_alpine --snapshot "$work/mysync.sqlite" "$@"
