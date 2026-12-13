# Myfiles deployment and recovery

The VPS keeps SQLite. Every application syncs small encrypted file records.
Web and iOS clients encrypt each new version with a random key and 4 MiB
XChaCha20-Poly1305 chunks. The encrypted record holds the key, metadata and
ordered ciphertext hashes. The client authenticates the size and position of
each chunk. The storage provider can see account prefixes, sizes and timing.
The server proxies each transfer and reads each new chunk back before
acknowledging it. Budget VPS traffic for uploads, downloads and backups.

## Server

Upgrade the server before publishing clients. Keep the existing SQLite path
and TLS proxy configuration. Allow request bodies of at least 5 MiB.
Configure exactly one of the following in the server environment.

- Local development uses `MYSYNC_OBJECTS=/var/lib/mysync/objects`. Give the
  service a private writable directory outside the site root.
- For Hetzner, install rclone alongside mysync in the Alpine/Linux environment.
  Configure a private S3 remote named `hetzner` with the bucket location's
  endpoint and region from the console. Set `RCLONE_CONFIG` to the service's
  private configuration file and `MYSYNC_OBJECTS_REMOTE=hetzner:YOUR-BUCKET/objects`.
  Use a dedicated empty prefix for this database. Grant only the required
  read, write and listing access. No public bucket or browser S3 keys are needed.

Without either setting object transfers fail. The rest of the suite can
still sync. Do not switch prefixes without copying and verifying the objects.
Never enable age-based expiry on primary objects. Even old chunks may still
be the only copy of a current document.

## Independent copies on Backblaze B2

For a native myos server with Alpine helpers, use the
[myos manual backup and restore scripts](myos/README.md).

Use a separate job with Python 3.10+, SQLite support and rclone. Configure
a read-only primary remote and a separate private B2 S3 remote named
`backblaze`. Keep backup credentials out of the web server environment.
Protect the job's environment and rclone config with owner-only permissions.

Set these variables for the job. Use absolute paths for cron.

```sh
MYSYNC_BIN=/opt/mysync/mysync
MYSYNC_DATA=/var/lib/mysync/mysync.sqlite
MYSYNC_OBJECTS_REMOTE=hetzner:YOUR-BUCKET/objects
RCLONE_CONFIG=/etc/mysync/backup-rclone.conf
RCLONE_CRYPT_REMOTE=backblaze:YOUR-BACKUP-BUCKET/archive
RCLONE_CRYPT_PASSWORD=REPLACE_WITH_RCLONE_OBSCURED_BACKUP_PASSWORD
```

For a local primary use `MYSYNC_OBJECTS` instead. Generate a separate strong
backup password, save it offline, and use the output of interactive
`rclone obscure -` for the password setting. Obscuring is reversible.
Retain the complete backup configuration and account password offline.
Without the backup password the database cannot be restored. Without the
account password restored records cannot be decrypted.

Export the job variables and run `python3 /opt/mysync/files-backup.py`.
It invokes `mysync backup` to get a consistent database with a new epoch,
copies new ciphertext chunks from its inventory, verifies newly written data,
checks lengths for older objects and uploads the database. A snapshot is
usable only after its completion marker has been written. The crypt layer
protects the whole database, including server settings. An inventory includes
unreferenced chunks because the server cannot read encrypted relationships.

Example crontab for a job environment stored in a private shell file.
Install the script at the indicated location. Monitor the exit code, output,
free space and age of the most recent successful snapshot. Avoid overlapping
jobs. A full audit downloads every backup object and can incur transfer fees.

```cron
15 2 * * 1-6 set -a; . /etc/mysync/backup.env && /usr/bin/python3 /opt/mysync/files-backup.py
15 2 * * 0 set -a; . /etc/mysync/backup.env && /usr/bin/python3 /opt/mysync/files-backup.py --audit
```

Configure provider-side version protection and restricted deletion rights
independently. The job does not set Object Lock or prune old snapshots.
A daily schedule can lose up to a day of unbacked changes. Sync status
confirms primary storage only.

## Recovery drill

With the backup job environment loaded, use a new destination with enough
space for all ciphertext. Select a completed snapshot, then run the restore.

```sh
python3 /opt/mysync/files-backup.py --list
python3 /opt/mysync/files-backup.py --restore SNAPSHOT_ID /srv/mysync-recovery
```

Restore checks the marker, SQLite integrity and every stored SHA-256.
On failure the directory is incomplete. Use another new directory for retries.
On success start an isolated server pointing `MYSYNC_DATA` at the restored
`mysync.sqlite` and `MYSYNC_OBJECTS` at its adjacent `objects` directory.
Sign in from a fresh browser profile, download samples and compare originals.
To return to S3 copy that directory's contents to a fresh prefix and verify
before switching. Stop the live server before changing its database or object
root. Keep its previous database, WAL, object storage and backups together.
Clients can replay newer metadata after an epoch change. They cannot recover
missing file bytes without another copy. Preserve the previous primary until
all newer files have been reconciled.

## Current limits

- Persistent data is capped by account and server quotas before it is
  accepted. Defaults are 10 GiB per account and 100 GiB for the server,
  including object bytes, current item blobs and revision blobs. Defaults
  also cap objects and items at 100,000 per account and 1,000,000 server-wide,
  and revisions at 1,000,000 per account and 10,000,000 server-wide.
  Override these with `MYSYNC_ACCOUNT_STORAGE_BYTES`,
  `MYSYNC_SERVER_STORAGE_BYTES`, `MYSYNC_ACCOUNT_OBJECTS`,
  `MYSYNC_SERVER_OBJECTS`, `MYSYNC_ACCOUNT_ITEMS`, `MYSYNC_SERVER_ITEMS`,
  `MYSYNC_ACCOUNT_REVISIONS` and `MYSYNC_SERVER_REVISIONS`. Keep the server
  byte limit below provisioned database and object capacity, and keep the
  account limit lower so one account cannot consume the shared reserve.
- Up to 256 GiB per file, in authenticated 4 MiB chunks. Update both
  clients before uploading large files. Browsing syncs metadata for the
  entire library, including one digest per chunk. Allow room for metadata,
  history, temporary files and backups in addition to the original bytes.
  Raising the default account quota is required for files above 10 GiB.
- Web downloads above 128 MiB require a browser with showSaveFilePicker
  (desktop Chrome or Edge over HTTPS). Previews stop at 32 MiB or less.
  On iOS choose a writable destination folder with space for the file.
  An existing file of the same name must be moved or renamed first.
- Keep the app open during transfers. Transient chunk failures retry up to
  three times. After interruption restart the transfer from the beginning.
  Failed writes release their quota reservation; a reservation left by a
  stopped server expires after 15 minutes. Limit registration to trusted
  users and configure provider billing alerts as additional safeguards.
- Version history covers synced revisions. Binning retains all versions.
  Move children out of folders before binning. There is no automatic permanent
  deletion, so increase a reached quota only after adding capacity.
- Offline caches hold the selected version's encrypted bytes. Browser eviction,
  sign-out or a new file version can require another download. Keep originals
  until a recovery drill succeeds.
- Existing note and task exports do not bundle attachments. Download originals
  through Files and retain the full backup for relationships and history.
- Remote transfers currently launch rclone per chunk. Benchmark backup and
  restore times before relying on this for large archives.

After building the web app, run `node app-web/test/files-large.mjs` to
check a simulated 200 GiB library, real chunk transfers over 128 MiB,
transient failures and corrupted data. Allow 150 MiB of temporary disk space.

For a local end-to-end test after building the server and site, run
`node app-web/test/files-e2e.mjs`. With rclone and Python installed, set
`TEST_LOCAL_S3=1 TEST_BACKUP=1` to include two disposable loopback S3 buckets,
an encrypted snapshot, an incremental audit and restoration.
