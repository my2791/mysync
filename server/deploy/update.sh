#!/bin/sh
# Updates the mysync server to the latest release, keeping the previous
# binary for a rollback.
#   sh /opt/mysync/update.sh            # update the binary, this script and backup tools
#   sh /opt/mysync/update.sh rollback   # go back to the previous binary
#
# Steps: download and verify the latest binary, back up the database, swap
# the binary (the old one becomes mysync.old), restart, wait for the server
# to answer. On timeout restore the old binary unless it couldn't start.
# run.sh must be running: it starts the new binary after the restart.
set -eu
# The database, its backups and the settings are the server's alone to read.
umask 077
REPO="${MYSYNC_REPO:-my2791/mysync}"
# Natively on myos (no Linux layer) everything is under /data/mysync, and the
# binary is the one built for myos.
if [ "$(uname -s)" = myos ]; then
  APP=/data/mysync DATA=/data/mysync/data KIND=myos
else
  APP=/opt/mysync DATA=/var/lib/mysync KIND=linux
fi
APP="${MYSYNC_APP:-$APP}"
DATA="${MYSYNC_HOME:-$DATA}"
BACKUPS="$DATA/backups"
PIDFILE="$DATA/mysync.pid"
BASE="${MYSYNC_RELEASES:-https://github.com/$REPO/releases/latest/download}"
FILE="mysync-$KIND-$(uname -m)"

say() { echo "update: $*"; }
die() { echo "update: $*" >&2; exit 1; }
# fetch FILE URL: wget where there is one (Alpine), else curl (myos).
fetch() {
  if command -v wget >/dev/null 2>&1; then
    wget -q -O "$1" "$2"
  else
    curl -fsSL -o "$1" "$2"
  fi
}

# What an earlier version left open to the machine's other users is closed:
# the backups are whole copies of the database.
private() {
  mode=$1; shift
  for path do
    [ -e "$path" ] || continue
    chmod "$mode" "$path" 2>/dev/null || say "$path can be read by other users, and that could not be changed"
  done
}
private 700 "$DATA" "$BACKUPS"
private 600 "$DATA/env" "$DATA"/mysync.sqlite* "$DATA/mysync.log" "$PIDFILE"
for entry in "$BACKUPS"/*; do
  if [ -f "$entry" ]; then private 600 "$entry"; fi
done

[ -f "$DATA/env" ] && { set -a; . "$DATA/env"; set +a; }
export MYSYNC_DATA="${MYSYNC_DATA:-$DATA/mysync.sqlite}"
LISTEN="${MYSYNC_LISTEN:-127.0.0.1:8080}"

recovering=no
running() { [ -s "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; }
restart() {
  # During a crash loop the PID may already belong to someone else.
  # run.sh picks up the replacement on its next attempt.
  [ "$recovering" = no ] || return 0
  [ -s "$PIDFILE" ] && kill "$(cat "$PIDFILE")" 2>/dev/null || true
}

healthy() {
  i=0
  sleep 3
  while [ $i -lt 30 ]; do
    fetch /dev/null "http://$LISTEN/v1/health" 2>/dev/null && return 0
    i=$((i + 1)); sleep 1
  done
  return 1
}

swap_back() {
  [ -f "$APP/mysync.old" ] || die "no previous binary ($APP/mysync.old)"
  mv "$APP/mysync" "$APP/mysync.failed"
  mv "$APP/mysync.old" "$APP/mysync"
  mv "$APP/mysync.failed" "$APP/mysync.old"
  restart
  healthy && say "back on $("$APP/mysync" --version)" || die "the server doesn't answer after the rollback either: see $DATA/mysync.log"
}

# Use the running release's embedded scripts, never an unrelated copy from
# main. A helper failure should not undo an otherwise healthy server update.
install_tools() {
  if [ "$KIND" = myos ]; then
    root=${ALPINE_ROOT:-/data/alpine}
    if [ ! -d "$root/etc" ]; then
      say "no Alpine root at $root; skipping optional S3 backup tools"
      result=$("$APP/mysync" install-updater "$APP") ||
        die "server is running but update.sh installation failed; correct the error and rerun update.sh"
      [ "$result" = "updater installed" ] || die "this release does not include the updater"
      say "$result"
      return 0
    fi
    set -- "$APP" "$root"
  else
    set -- "$APP"
  fi
  result=$("$APP/mysync" install-backup-tools "$@") ||
    die "server is running but script installation failed; correct the error and rerun update.sh"
  # Old servers print usage and exit successfully for unknown commands.
  [ "$result" = "backup tools installed" ] || die "this release does not include backup tools"
  say "$result"
}

[ -s "$PIDFILE" ] || die "start the server with run.sh first"

if [ "${1:-}" = rollback ]; then
  running || die "the server isn't running: start it with run.sh first"
  swap_back
  exit 0
fi

cd "$APP"
say "downloading $BASE/$FILE"
fetch mysync.new "$BASE/$FILE" || die "download failed"
fetch mysync.new.sha256 "$BASE/$FILE.sha256" || die "download of the checksum failed"
expected="$(cut -d' ' -f1 mysync.new.sha256)"
actual="$(sha256sum mysync.new | cut -d' ' -f1)"
rm -f mysync.new.sha256
[ "$expected" = "$actual" ] || { rm -f mysync.new; die "the download is damaged (checksum mismatch)"; }
chmod +x mysync.new

latest="$(./mysync.new --version)" || { rm -f mysync.new; die "the new binary doesn't run here"; }
if current="$("$APP/mysync" --version)"; then
  running || die "the server isn't running: start it with run.sh first"
else
  [ -f mysync ] || die "missing installed binary"
  if fetch /dev/null "http://$LISTEN/v1/health" 2>/dev/null; then
    die "installed version check failed but the server is responding; refusing recovery"
  fi
  recovering=yes
  current="cannot start; recovering with the verified download"
fi
if [ "$recovering" = no ] && [ "$current" = "$latest" ]; then
  rm -f mysync.new
  # This may be a retry after a slow recovery. A live PID isn't readiness.
  fetch /dev/null "http://$LISTEN/v1/health" 2>/dev/null ||
    die "installed version isn't answering yet; see $DATA/mysync.log and retry"
  say "already up to date: $current"
  install_tools
  exit 0
fi
say "installed: $current"
say "latest:    $latest"

mkdir -p "$BACKUPS"
backup="$BACKUPS/mysync-$(date +%Y%m%d-%H%M%S).sqlite"
if [ "$recovering" = yes ]; then
  # Older releases may print usage and succeed for unknown commands.
  [ ! -e "$backup" ] || die "backup already exists; retry in a second"
  ./mysync.new backup-before-update "$backup" >/dev/null && [ -s "$backup" ] || {
    rm -f mysync.new
    die "pre-update backup failed or unsupported by this release; no binary was replaced"
  }
else
  "$APP/mysync" backup "$backup" >/dev/null || { rm -f mysync.new; die "database backup failed; nothing was changed"; }
fi
say "database backed up to $backup"
ls -1t "$BACKUPS"/mysync-*.sqlite 2>/dev/null | tail -n +6 | xargs -r rm -f

cp -p mysync mysync.old.tmp
mv mysync.old.tmp mysync.old
mv mysync.new mysync
restart
if healthy; then
  say "done: now on $latest (previous binary kept; 'update.sh rollback' goes back)"
  install_tools
elif [ "$recovering" = yes ]; then
  # run.sh may still be starting this version. The old one cannot start.
  die "recovery timed out; left $latest installed. Check $DATA/mysync.log and rerun update.sh when healthy"
else
  echo "update: the new version doesn't answer; rolling back (log: $DATA/mysync.log)" >&2
  swap_back
  exit 1
fi
