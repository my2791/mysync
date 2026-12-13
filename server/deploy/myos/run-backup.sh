#!/bin/sh
# Runs inside Alpine. The server's rclone wrapper never loads backup settings.
set -eu
umask 077
cd /etc/mysync
RCLONE_CRYPT_REMOTE=$(cat backup.remote)
RCLONE_CRYPT_PASSWORD=$(cat backup.pass)
test -n "$RCLONE_CRYPT_REMOTE" && test -n "$RCLONE_CRYPT_PASSWORD" || exit 1
export RCLONE_CRYPT_REMOTE RCLONE_CRYPT_PASSWORD
export RCLONE_CONFIG=/etc/mysync/backup-rclone.conf
case "${1:-}" in
    --snapshot)
        # Prefer a dedicated read-only primary remote. Reusing the service
        # remote requires an explicit local opt-in.
        if [ -f reuse-primary ]; then
            combined=$(mktemp /etc/mysync/combined.XXXXXXXX)
            cleanup() { rm -f "$combined"; }
            trap cleanup EXIT
            { cat rclone.conf; echo; cat backup-rclone.conf; } > "$combined"
            RCLONE_CONFIG=$combined
        fi ;;
    --list|--restore) ;;
    *) echo "Use the native backup.sh entry point." >&2; exit 2 ;;
esac
python3 files-backup.py "$@"
