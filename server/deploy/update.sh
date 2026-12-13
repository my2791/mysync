#!/bin/sh
# Updates the mysync server to the latest release, keeping the previous
# binary for a rollback.
#   sh /opt/mysync/update.sh            # update the binary and backup tools
#   sh /opt/mysync/update.sh rollback   # go back to the previous binary
#
# Steps: download and verify the latest binary, back up the database, swap
# the binary (the old one becomes mysync.old), restart, wait for the server
# to answer. If it doesn't within 30s, the old binary is put back.
# run.sh must be running: it starts the new binary after the restart.
set -eu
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
private_file() {
  path=$1
  if [ -e "$path" ] || [ -L "$path" ]; then
    [ -f "$path" ] && [ ! -L "$path" ] || die "expected a regular file at $path"
    chmod 600 "$path" || die "cannot make $path private"
  fi
}
secure_data() {
  mkdir -p "$DATA" || die "cannot create $DATA"
  [ -d "$DATA" ] && [ ! -L "$DATA" ] || die "expected a directory at $DATA"
  chmod 700 "$DATA" || die "cannot make $DATA private"
  for file in "$DATA/env" "$DATA/mysync.sqlite" "$DATA/mysync.sqlite-wal" \
    "$DATA/mysync.sqlite-shm" "$DATA/mysync.sqlite-journal" "$DATA/mysync.log" "$PIDFILE"; do
    private_file "$file"
  done
  if [ -e "$BACKUPS" ] || [ -L "$BACKUPS" ]; then
    [ -d "$BACKUPS" ] && [ ! -L "$BACKUPS" ] || die "expected a directory at $BACKUPS"
    chmod 700 "$BACKUPS" || die "cannot make $BACKUPS private"
    for file in "$BACKUPS"/*; do
      [ -e "$file" ] || [ -L "$file" ] || continue
      private_file "$file"
    done
  fi
}
# fetch FILE URL: wget where there is one (Alpine), else curl (myos).
fetch() {
  if command -v wget >/dev/null 2>&1; then
    wget -q -O "$1" "$2"
  else
    curl -fsSL -o "$1" "$2"
  fi
}

secure_data
[ -f "$DATA/env" ] && { set -a; . "$DATA/env"; set +a; }
export MYSYNC_DATA="${MYSYNC_DATA:-$DATA/mysync.sqlite}"
LISTEN="${MYSYNC_LISTEN:-127.0.0.1:8080}"

restart() { [ -s "$PIDFILE" ] && kill "$(cat "$PIDFILE")" 2>/dev/null || true; }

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
      return 0
    fi
    set -- "$APP" "$root"
  else
    set -- "$APP"
  fi
  result=$("$APP/mysync" install-backup-tools "$@") ||
    die "server is running but backup tools failed to install; correct the error and rerun update.sh"
  # Old servers print usage and exit successfully for unknown commands.
  [ "$result" = "backup tools installed" ] || die "this release does not include backup tools"
  say "$result"
}

[ -s "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null || die "the server isn't running: start it with run.sh first"

if [ "${1:-}" = rollback ]; then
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

current="$("$APP/mysync" --version)"
latest="$(./mysync.new --version)" || { rm -f mysync.new; die "the new binary doesn't run here"; }
if [ "$current" = "$latest" ]; then
  rm -f mysync.new
  say "already up to date: $current"
  install_tools
  exit 0
fi
say "installed: $current"
say "latest:    $latest"

mkdir -p "$BACKUPS"
chmod 700 "$BACKUPS"
backup="$BACKUPS/mysync-$(date +%Y%m%d-%H%M%S).sqlite"
"$APP/mysync" backup "$backup" >/dev/null || { rm -f mysync.new; die "database backup failed; nothing was changed"; }
say "database backed up to $backup"
ls -1t "$BACKUPS"/mysync-*.sqlite 2>/dev/null | tail -n +6 | xargs -r rm -f

mv mysync mysync.old
mv mysync.new mysync
restart
if healthy; then
  say "done: now on $latest (previous binary kept; 'update.sh rollback' goes back)"
  install_tools
else
  echo "update: the new version doesn't answer; rolling back (log: $DATA/mysync.log)" >&2
  swap_back
  exit 1
fi
