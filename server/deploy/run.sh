#!/bin/sh
# Runs the mysync server and restarts it whenever it exits.
#   sh /opt/mysync/run.sh            # run (stays in the foreground)
#   sh /opt/mysync/run.sh restart    # after editing /var/lib/mysync/env
# Settings: /var/lib/mysync/env. Log: /var/lib/mysync/mysync.log
# Natively on myos (no Linux layer) everything is under /data/mysync instead:
# the settings and the log in /data/mysync/data.
set -u
# The database, the settings and the log are the server's alone to read.
umask 077
if [ "$(uname -s)" = myos ]; then
  APP=/data/mysync DATA=/data/mysync/data
else
  APP=/opt/mysync DATA=/var/lib/mysync
fi
APP="${MYSYNC_APP:-$APP}"
DATA="${MYSYNC_HOME:-$DATA}"
PIDFILE="$DATA/mysync.pid"

if [ "${1:-}" = restart ]; then
  [ -s "$PIDFILE" ] && kill "$(cat "$PIDFILE")" 2>/dev/null \
    && echo "server stopped; run.sh brings it back in 2s" \
    || echo "no running server found ($PIDFILE)"
  exit 0
fi

mkdir -p "$DATA" && cd "$DATA" || exit 1
# What an earlier run.sh left open to the machine's other users is closed.
# The server starts all the same where that cannot be done.
private() {
  mode=$1; shift
  for path do
    [ -e "$path" ] || continue
    chmod "$mode" "$path" 2>/dev/null || echo "$(date) $path can be read by other users, and that could not be changed" >> "$DATA/mysync.log"
  done
}
private 700 "$DATA" "$DATA/backups"
private 600 "$DATA/env" "$DATA"/mysync.sqlite* "$DATA/mysync.log" "$PIDFILE" "$DATA"/backups/*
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
