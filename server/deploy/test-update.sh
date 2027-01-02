#!/bin/sh
# Exercise the real updater against a local release, without a VPS or S3.
set -eu
server=$1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export MYSYNC_APP="$work/app" MYSYNC_HOME="$work/data" ALPINE_ROOT="$work/alpine"
export MYSYNC_RELEASES="$work/release"
dir="$ALPINE_ROOT/etc/mysync"
mkdir -p "$MYSYNC_APP" "$MYSYNC_HOME" "$MYSYNC_RELEASES" "$work/bin"
echo $$ > "$MYSYNC_HOME/mysync.pid"
echo 'MYSYNC_LISTEN=127.0.0.1:3100' > "$MYSYNC_HOME/env"
mkdir "$MYSYNC_HOME/backups"
echo old > "$MYSYNC_HOME/backups/old.sqlite"
chmod 755 "$MYSYNC_HOME" "$MYSYNC_HOME/backups"
chmod 644 "$MYSYNC_HOME/mysync.pid" "$MYSYNC_HOME/env" "$MYSYNC_HOME/backups/old.sqlite"
cp "$server" "$MYSYNC_APP/mysync"
cat > "$work/bin/wget" <<'EOF'
#!/bin/sh
set -eu
case "$4" in
  */v1/health)
    if [ -f "$MYSYNC_HOME/slow-start" ]; then
      test -f "$MYSYNC_HOME/ready" && kill -0 "$(cat "$MYSYNC_HOME/started")"
    else
      cmp -s "$MYSYNC_APP/mysync" "$file"
    fi
    exit ;;
esac
cp "$4" "$3"
EOF
cat > "$work/bin/uname" <<'EOF'
#!/bin/sh
case "$1" in -s) echo "$SYSTEM";; -m) echo x86_64;; esac
EOF
chmod +x "$work/bin/"*
export PATH="$work/bin:$PATH"
update() { sh server/deploy/update.sh; }
release() {
  export file="$MYSYNC_RELEASES/mysync-$1-x86_64"
  cp "$server" "$file"
  sha256sum "$file" > "$file.sha256"
}

export SYSTEM=Linux
release linux
# An older script can finish even as its own path is replaced.
cp server/deploy/update.sh "$MYSYNC_APP/update.sh"
echo '# older updater' >> "$MYSYNC_APP/update.sh"
cp "$MYSYNC_APP/update.sh" "$work/older"
sh "$MYSYNC_APP/update.sh"
cmp server/deploy/update.sh "$MYSYNC_APP/update.sh"
cmp "$work/older" "$MYSYNC_APP/update.sh.previous"
test -x "$MYSYNC_APP/update.sh"
sh "$MYSYNC_APP/update.sh"
cmp "$work/older" "$MYSYNC_APP/update.sh.previous"
cmp server/deploy/files-backup.py "$MYSYNC_APP/files-backup.py"
test "$(stat -c %a "$MYSYNC_HOME")" = 700
test "$(stat -c %a "$MYSYNC_HOME/env")" = 600
test "$(stat -c %a "$MYSYNC_HOME/backups")" = 700
test "$(stat -c %a "$MYSYNC_HOME/backups/old.sqlite")" = 600

export SYSTEM=myos
release myos
rm "$MYSYNC_APP/update.sh"
update
cmp server/deploy/update.sh "$MYSYNC_APP/update.sh"
test ! -e "$ALPINE_ROOT"
mkdir -p "$dir"
for f in rclone.conf backup-rclone.conf backup.pass; do echo "keep $f" > "$dir/$f"; done
echo 'old native launcher' > "$MYSYNC_APP/backup.sh"
cat > "$dir/run-backup.sh" <<'EOF'
export RCLONE_CRYPT_REMOTE=backblaze:example-bucket/archive
{ cat rclone.conf; echo; cat backup-rclone.conf; } > "$RCLONE_CONFIG"
python3 files-staged.py "$@"
EOF
cp "$dir/run-backup.sh" "$work/old"
cp "$work/older" "$MYSYNC_APP/update.sh"
echo damaged >> "$file"
if update; then exit 1; fi
cmp "$work/older" "$MYSYNC_APP/update.sh"
cmp "$work/old" "$dir/run-backup.sh"
test ! -e "$dir/backup.remote"
release myos
update
cmp server/deploy/update.sh "$MYSYNC_APP/update.sh"
cmp "$work/older" "$MYSYNC_APP/update.sh.previous"
cmp "$work/old" "$dir/run-backup.sh.previous"
test "$(stat -c %a "$dir")" = 700
test "$(cat "$dir/backup.remote")" = backblaze:example-bucket/archive
test -f "$dir/reuse-primary"
test -x "$MYSYNC_APP/bin/rclone"
test -x "$MYSYNC_APP/bin/s3-python"
cmp server/deploy/myos/s3-python "$MYSYNC_APP/bin/s3-python"
cmp server/deploy/myos/rclone "$MYSYNC_APP/bin/rclone"
cmp server/deploy/myos/backup.sh "$MYSYNC_APP/backup.sh"
cmp server/deploy/myos/run-backup.sh "$dir/run-backup.sh"
cmp server/deploy/myos/set-password.py "$dir/set-password.py"
cmp server/deploy/files-backup.py "$dir/files-backup.py"

# Reinstall a missing file, preserve settings and leave previous copies alone.
rm "$dir/set-password.py" "$dir/reuse-primary"
echo backblaze:changed/archive > "$dir/backup.remote"
update
test ! -e "$dir/reuse-primary"
test "$(cat "$dir/backup.remote")" = backblaze:changed/archive
cmp server/deploy/myos/set-password.py "$dir/set-password.py"
cmp "$work/old" "$dir/run-backup.sh.previous"
for f in rclone.conf backup-rclone.conf backup.pass; do test "$(cat "$dir/$f")" = "keep $f"; done
test "$(cat "$MYSYNC_HOME/env")" = 'MYSYNC_LISTEN=127.0.0.1:3100'

# A blocked destination must not leave a partially upgraded set of scripts.
echo old > "$dir/files-backup.py"
rm "$dir/run-backup.sh"
mkdir "$dir/run-backup.sh"
cp "$work/older" "$MYSYNC_APP/update.sh"
if update; then exit 1; fi
test "$(cat "$dir/files-backup.py")" = old
cmp "$work/older" "$MYSYNC_APP/update.sh"

# After a myos upgrade even --version may panic. Between retries the
# supervisor's last child has already exited.
export ALPINE_ROOT="$work/no-alpine"
echo 99999999 > "$MYSYNC_HOME/mysync.pid"
printf '#!/bin/sh\nexit 101\n' > "$work/broken"
chmod +x "$work/broken"
cp "$work/broken" "$work/installed"
mv "$work/installed" "$MYSYNC_APP/mysync"
db="$MYSYNC_HOME/mysync.sqlite"
if update; then exit 1; fi
test ! -e "$db"
cmp "$work/broken" "$MYSYNC_APP/mysync"

# A minimal old schema must survive the backup without initialization.
python3 - "$db" <<'PY'
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute("CREATE TABLE settings(name TEXT PRIMARY KEY, value)")
    db.execute("INSERT INTO settings VALUES ('epoch', 'original')")
PY
cp "$db" "$work/before"
# Old releases print usage and exit zero for an unknown subcommand.
printf '#!/bin/sh\necho usage\n' > "$file"
sha256sum "$file" > "$file.sha256"
if update; then exit 1; fi
cmp "$work/broken" "$MYSYNC_APP/mysync"
release myos
update
cmp "$work/before" "$db"
cmp "$work/broken" "$MYSYNC_APP/mysync.old"
cmp "$server" "$MYSYNC_APP/mysync"
cmp server/deploy/update.sh "$MYSYNC_APP/update.sh"
python3 - "$MYSYNC_HOME"/backups/mysync-*.sqlite <<'PY'
import sqlite3, sys
assert len(sys.argv) == 2
with sqlite3.connect(sys.argv[1]) as db:
    assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
    assert db.execute("SELECT value FROM settings WHERE name='epoch'").fetchone()[0] != "original"
PY

# Let the real supervisor launch a replacement that stays alive but
# misses the health deadline. Its readiness is independent of the file
# currently installed at $MYSYNC_APP/mysync.
mv "$MYSYNC_APP/mysync" "$MYSYNC_APP/server"
cp "$work/broken" "$MYSYNC_APP/mysync"
cp "$work/older" "$MYSYNC_APP/update.sh"
touch "$MYSYNC_HOME/slow-start"
cat > "$file" <<'EOF'
#!/bin/sh
if [ "$#" -gt 0 ]; then exec "$MYSYNC_APP/server" "$@"; fi
echo $$ > "$MYSYNC_HOME/started"
exec /bin/sleep 120
EOF
sha256sum "$file" > "$file.sha256"
# Shorten the updater's polling interval, keeping the initial wait for run.sh.
printf '#!/bin/sh\nif [ "$1" != 1 ]; then exec /bin/sleep "$@"; fi\n' > "$work/bin/sleep"
chmod +x "$work/bin/sleep"
rm "$MYSYNC_HOME/mysync.pid"
sh server/deploy/run.sh &
supervisor=$!
trap '
  kill "$supervisor" 2>/dev/null || :
  if [ -s "$MYSYNC_HOME/started" ]; then kill "$(cat "$MYSYNC_HOME/started")" 2>/dev/null || :; fi
  rm -rf "$work"
' EXIT
/bin/sleep 1
test -s "$MYSYNC_HOME/mysync.pid"
if update; then exit 1; fi
kill -0 "$(cat "$MYSYNC_HOME/started")"
cmp "$file" "$MYSYNC_APP/mysync"
cmp "$work/broken" "$MYSYNC_APP/mysync.old"
cmp "$work/older" "$MYSYNC_APP/update.sh"
if update; then exit 1; fi
touch "$MYSYNC_HOME/ready"
update
cmp server/deploy/update.sh "$MYSYNC_APP/update.sh"
