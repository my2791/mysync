#!/bin/sh
# Runs the mysync server and restarts it whenever it exits.
#   sh /opt/mysync/run.sh            # run (stays in the foreground)
#   sh /opt/mysync/run.sh restart    # after editing /var/lib/mysync/env
# Settings: /var/lib/mysync/env. Log: /var/lib/mysync/mysync.log
# Natively on myos (no Linux layer) everything is under /data/mysync instead:
# the settings and the log in /data/mysync/data.
set -u
umask 077
if [ "$(uname -s)" = myos ]; then
  APP=/data/mysync DATA=/data/mysync/data
else
  APP=/opt/mysync DATA=/var/lib/mysync
fi
APP="${MYSYNC_APP:-$APP}"
DATA="${MYSYNC_HOME:-$DATA}"
PIDFILE="$DATA/mysync.pid"

fail() { echo "run: $*" >&2; exit 1; }
private_file() {
  path=$1
  if [ -e "$path" ] || [ -L "$path" ]; then
    [ -f "$path" ] && [ ! -L "$path" ] || fail "expected a regular file at $path"
    chmod 600 "$path" || fail "cannot make $path private"
  fi
}

# Repair state created by older releases before reading settings or opening
# SQLite. Refuse links and special files instead of applying permissions to an
# attacker-selected target.
mkdir -p "$DATA" || fail "cannot create $DATA"
[ -d "$DATA" ] && [ ! -L "$DATA" ] || fail "expected a directory at $DATA"
chmod 700 "$DATA" || fail "cannot make $DATA private"
for file in "$DATA/env" "$DATA/mysync.sqlite" "$DATA/mysync.sqlite-wal" \
  "$DATA/mysync.sqlite-shm" "$DATA/mysync.sqlite-journal" "$DATA/mysync.log" "$PIDFILE"; do
  private_file "$file"
done
if [ -e "$DATA/backups" ] || [ -L "$DATA/backups" ]; then
  [ -d "$DATA/backups" ] && [ ! -L "$DATA/backups" ] || fail "expected a directory at $DATA/backups"
  chmod 700 "$DATA/backups" || fail "cannot make $DATA/backups private"
  for file in "$DATA/backups"/*; do
    [ -e "$file" ] || [ -L "$file" ] || continue
    private_file "$file"
  done
fi

if [ "${1:-}" = restart ]; then
  [ -s "$PIDFILE" ] && kill "$(cat "$PIDFILE")" 2>/dev/null \
    && echo "server stopped; run.sh brings it back in 2s" \
    || echo "no running server found ($PIDFILE)"
  exit 0
fi

cd "$DATA" || exit 1
while :; do
  (
    set -a
    [ -f "$DATA/env" ] && . "$DATA/env"
    MYSYNC_DATA="${MYSYNC_DATA:-$DATA/mysync.sqlite}"
    set +a
    exec "$APP/mysync"
  ) >> "$DATA/mysync.log" 2>&1 &
  echo $! > "$PIDFILE"
  wait $!
  status=$?
  echo "$(date) server exited ($status), restarting in 2s" >> "$DATA/mysync.log"
  sleep 2
done
