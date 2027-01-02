# Native myos with S3 and manual encrypted backups

The [native server](../README.md#natively-on-myos-without-the-linux-layer) owns the live SQLite
database. Its rclone wrapper uses Alpine for S3 transfers. A manual backup
runs the native `mysync backup` command first, then passes that closed,
consistent snapshot to Python in Alpine. Each run gets its own private
staging directory. Never pass the live database to `--snapshot`.

## What to keep for recovery

- The mysync account password unlocks the application's encrypted records
  and file keys. Keep your second factor or recovery method too.
- The separate rclone crypt password protects the entire SQLite snapshot,
  including server settings, plus backup filenames and already encrypted
  file chunks. The B2 application key alone cannot decrypt these backups.
- Keep that password, the B2 endpoint, bucket and archive prefix, and a
  way to regain B2 access independently of mysync and the VPS. Treat
  `backup.pass` as a secret. Rclone's obscuring is reversible. A compromised
  VPS can access this outer layer. Changing the password or prefix makes
  existing backups inaccessible with the new settings.

## Install

Run these commands in the native shell. The server stays native. Its backup
helpers require a working Alpine root at `/data/alpine`. If the root is
absent, updates skip the optional helpers. Prepare Alpine once:

```sh
linux --root /data/alpine apk add rclone python3
linux --root /data/alpine sh -c 'umask 077; mkdir -p /etc/mysync; chmod 700 /etc/mysync'
```

**Existing VPS with an old updater:** versions that install backup tools
also install the bundled updater from releases that include it. If yours
skips that step, run `cd /data/mysync && ./mysync install-updater .` once
after updating to such a release. If the old server cannot start, install
the updater first using that release's full Git commit for `COMMIT` below.

```sh
cd /data/mysync
R=https://raw.githubusercontent.com/my2791/mysync/COMMIT/server/deploy
curl -fsSL "$R/update.sh" -o update.sh.new && sh -n update.sh.new &&
  cp -p update.sh update.sh.previous && mv update.sh.new update.sh
```

**Install or update** with the server running and no backup in progress:

```sh
sh /data/mysync/update.sh
```

Look for `backup tools installed`. This works even if the server binary
is already current. The verified release contains the following files:

| File relative to this guide | Destination on myos |
| --- | --- |
| `rclone` | `/data/mysync/bin/rclone` |
| `s3-python` | `/data/mysync/bin/s3-python` |
| `backup.sh` | `/data/mysync/backup.sh` |
| `run-backup.sh` | `/data/alpine/etc/mysync/run-backup.sh` |
| `set-password.py` | `/data/alpine/etc/mysync/set-password.py` |
| [../files-backup.py](../files-backup.py) | `/data/alpine/etc/mysync/files-backup.py` |

The installer manages these six paths and `/data/mysync/update.sh`, makes the wrappers executable and
keeps replaced scripts with a `.previous` suffix. The wrappers assume
`/bin/etc/linux`. Check with `command -v linux`. The installer never runs a
cloud backup, changes its schedule or replaces existing configuration files.

For the original hand-installed `files-staged.py` setup, the installer
copies the inline `backblaze:BUCKET/archive` destination into a missing
`backup.remote` and records the old combined-config behavior in
`reuse-primary`. It leaves `files-staged.py` and the old snapshot alone.
If the launcher uses a custom destination, set `backup.remote` yourself
before upgrading. Verify migration with `sh /data/mysync/backup.sh --list`
and compare the IDs to your previous backups. Do not regenerate the password.

## Configure storage

All paths in this section under `/etc/mysync` are **inside Alpine**. Keep
the files private to the account that runs the commands. Never commit them.
Reuse existing configurations if already set up.

1. Configure a private primary remote called `hetzner` in `rclone.conf`.
   Use the bucket's location and S3 endpoint. In the native server's
   `/data/mysync/data/env`, set the following, preserving the existing
   database path and other settings. Use only one object backend. Restart
   with `sh /data/mysync/run.sh restart` if the server settings changed.

   ```sh
   PATH=/data/mysync/bin:$PATH
   MYSYNC_OBJECTS_REMOTE=hetzner:YOUR-PRIMARY-BUCKET/objects
   ```

   To enable [persistent S3 uploads](../files.md#optional-persistent-s3-uploads)
   on a compatible plain S3 remote, install boto3 1.36 or newer in Alpine with
   `linux --root /data/alpine apk add py3-boto3`. Include the HTTPS scheme
   in the rclone endpoint, for example `endpoint = https://fsn1.your-objectstorage.com`.
   Use the endpoint for your bucket’s region. Set
   `MYSYNC_S3_PYTHON=/data/mysync/bin/s3-python` in the native server env
   and restart. The wrapper uses the existing private rclone configuration.
   Leave the variable unset to keep the original rclone write path.

2. Configure `backblaze` in `backup-rclone.conf` using a private, separate
   B2 bucket and a bucket-scoped application key. For S3 use provider
   `Other`, the region and HTTPS endpoint shown by B2, and
   `no_check_bucket = true` for an existing bucket. Use the interactive
   wizard to avoid putting secrets in command history.

   ```sh
   linux --root /data/alpine rclone config --config /etc/mysync/backup-rclone.conf
   ```

3. Prefer a read-only `hetzner` remote in the backup configuration. If
   reusing the service's write-capable credentials instead, omit that
   second `hetzner` definition and run
   `linux --root /data/alpine touch /etc/mysync/reuse-primary`.
   The launcher then combines the two configs temporarily for backups.
   Listing and restoring need only the backup configuration.

4. Set the target in `backup.remote` to one line, for example
   `backblaze:YOUR-BACKUP-BUCKET/archive`. Keep the exact existing prefix
   if upgrading. To create a new password file, run the following and
   enter the password from your independent recovery copy at the hidden
   prompts. Skip this if you already have `backup.pass`.

   ```sh
   linux --root /data/alpine python3 /etc/mysync/set-password.py
   ```

## Run and verify

```sh
sh /data/mysync/backup.sh
sh /data/mysync/backup.sh --list
sh /data/mysync/backup.sh --restore SNAPSHOT_ID /etc/mysync/restore-test
```

Expect `Verified snapshot` with a new ID. Only completed snapshots appear
in the list. The restore directory must be new and is relative to the
Alpine filesystem. The example appears on myos under
`/data/alpine/etc/mysync/restore-test`. Verify the restored SQLite database
and all chunks with the restore command, then follow the
[isolated recovery drill](../files.md#recovery-drill) before replacing live data.
On a replacement machine you can run `sh /etc/mysync/run-backup.sh --list`
and `--restore` directly inside Alpine without the server or primary bucket.

Use `sh /data/mysync/backup.sh --audit` periodically to download and hash
all previously backed-up chunks as well. Normal runs check existing sizes,
verify new chunks and store a full database snapshot each time. Allow for
transfer costs and disk space. Avoid overlapping runs. Check for leftover
private staging directories and combined configs after interrupted jobs.
These commands never schedule or prune backups. Object Lock retention
requires separate configuration. A new snapshot does not renew the retention
of older shared chunks. Never expire chunks based on age alone.

For a disposable local test with Python and rclone installed, run
`python3 server/deploy/myos/test-backup.py` from the checkout root.
