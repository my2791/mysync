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
  file="$MYSYNC_RELEASES/mysync-$1-x86_64"
  cp "$server" "$file"
  sha256sum "$file" > "$file.sha256"
}

export SYSTEM=Linux
release linux
update
cmp server/deploy/files-backup.py "$MYSYNC_APP/files-backup.py"
test "$(stat -c %a "$MYSYNC_HOME")" = 700
test "$(stat -c %a "$MYSYNC_HOME/env")" = 600
test "$(stat -c %a "$MYSYNC_HOME/backups")" = 700
test "$(stat -c %a "$MYSYNC_HOME/backups/old.sqlite")" = 600

export SYSTEM=myos
release myos
update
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
echo damaged >> "$file"
if update; then exit 1; fi
cmp "$work/old" "$dir/run-backup.sh"
test ! -e "$dir/backup.remote"
release myos
update
cmp "$work/old" "$dir/run-backup.sh.previous"
test "$(stat -c %a "$dir")" = 700
test "$(cat "$dir/backup.remote")" = backblaze:example-bucket/archive
test -f "$dir/reuse-primary"
test -x "$MYSYNC_APP/bin/rclone"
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
if update; then exit 1; fi
test "$(cat "$dir/files-backup.py")" = old
