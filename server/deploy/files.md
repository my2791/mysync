# Myfiles deployment and recovery

The VPS keeps SQLite. Every application syncs small encrypted file records.
Web and iOS clients encrypt each new version with a random key and 4 MiB
XChaCha20-Poly1305 chunks. The encrypted record holds the key, metadata and
ordered ciphertext hashes. The client authenticates the size and position of
each chunk. The storage provider can see account prefixes, sizes and timing.
The server proxies each transfer and verifies storage before acknowledging
each new chunk. By default it reads the entire chunk back. Budget VPS traffic for uploads, downloads and backups.

The photos of books in Mybooks and of recipes in Myrecipes are kept the same
way, in the same storage and under the same limits. Nothing more is
configured for them. A server without file storage runs Mybooks and
Myrecipes as before; only adding a photo fails.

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
  read, write, listing and delete access. Without delete access everything
  else works, but files deleted for good keep their chunks in the bucket.
  They stay counted toward a storage limit, and the server logs a failed
  removal when it tries again: at the account's next removal, when it
  starts, and every hour.
  No public bucket or browser S3 keys are needed.

Without either setting object transfers fail. The rest of the suite can
still sync. Do not switch prefixes without copying and verifying the objects.
Never enable age-based expiry on primary objects. Even old chunks may still
be the only copy of a current document.

### Optional persistent S3 uploads

For a plain S3 remote, install Python 3.10+ and boto3 (1.36 or newer) in
a dedicated environment. Set `MYSYNC_S3_PYTHON` to that interpreter's
absolute path and restart the server. On myos use the [Alpine wrapper](myos/README.md).
Keep `MYSYNC_OBJECTS_REMOTE`, the bucket and the prefix unchanged. Downloads,
deletion and backups still use rclone. Unset the new variable and restart
to return to rclone for writes too.

The worker reads the same private INI file specified by `RCLONE_CONFIG`.
Use a direct S3 remote with an explicit HTTPS endpoint, region and static
access keys. Avoid environment overrides. The worker rejects unsupported
options, including custom encryption settings, instead of ignoring them.
For crypt, aliases, temporary credentials, or encrypted configuration
files keep the default transport. Restart after rotating credentials.
Test with a small upload and compare the downloaded contents before a large
import. Worker failures fail the upload and leave it eligible for retry.

Up to four Python workers reuse connections across requests. Each receives
only ciphertext and the account-relative object path through a private pipe.
The server checks the ciphertext digest before storage. A matching S3
SHA-256 acknowledgment and an independent HEAD with the same checksum and
length avoid downloading the object again. A missing checksum triggers
a full byte comparison. A mismatch fails the upload. ETags alone never
suffice. Set `MYSYNC_UPLOAD_TIMING=1` temporarily to log sizes and elapsed
milliseconds for writes and verification. Unset it after testing.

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

- Up to 256 GiB per file, in authenticated 4 MiB chunks. Update both
  clients before uploading large files. Browsing syncs metadata for the
  entire library, including one digest per chunk. Allow room for metadata,
  history, temporary files and backups in addition to the original bytes.
- Web downloads above 128 MiB require a browser with showSaveFilePicker
  (desktop Chrome or Edge over HTTPS). Previews stop at 32 MiB or less.
  On iOS choose a writable destination folder with space for the file.
  An existing file of the same name must be moved or renamed first.
- Keep the app open during transfers. Transient chunk failures retry up to
  three times. After interruption restart the transfer from the beginning.
  Chunks go only when a file is deleted for good from the bin, and, unless
  you set one, there is no limit on what an account stores: see "Storage
  limits" in the [server guide](README.md).
  Limit registration to trusted users and configure billing alerts.
- Version history covers synced revisions. Binning retains all versions.
  Nothing is deleted for good automatically. Deleting a file from the bin,
  or emptying the bin, removes the chunks of all its versions from primary
  storage once the deletion has synced, and frees their room in a storage
  limit. This needs a server and clients from this version on; with an older
  server the chunks stay. Chunks shared with a file that still exists (a
  conflict copy) stay; an older version of a file that still exists does
  not keep them, so after a conflict copy is deleted for good the version
  of the original it was a copy of can no longer be opened from its
  history. The device that deleted the file decides which chunks are
  nobody's, and the server takes its word only if that device has seen
  every change of the account: when another device has changed anything
  since (it may have restored a file that shares a chunk), the server
  refuses, and the app asks again after its next sync. For the same reason
  the app asks for nothing while a file change of its own has not synced
  yet (a replaced file still has its old chunks as its current version on
  the server); removal follows the sync that sends it. Encrypted records of the deleted file remain in the
  database, and backup snapshots keep the chunks they already hold, so
  restoring a snapshot together with its objects brings such a file back.
  A chunk is gone for the account at once. It leaves primary storage, and
  stops counting toward a limit, when the storage has confirmed it. While a
  backup may still be copying (for six hours after `mysync backup` made its
  database copy) a chunk that copy lists is kept, so the snapshot stays
  whole; a backup that runs longer than that can fail on such a chunk and
  succeeds on its next run. A slow storage delays only the removal: other
  transfers go on meanwhile.
- Offline caches hold the selected version's encrypted bytes. Browser eviction,
  sign-out or a new file version can require another download. Keep originals
  until a recovery drill succeeds.
- Existing note and task exports do not bundle attachments. Download originals
  through Files and retain the full backup for relationships and history.
- Remote downloads and default uploads launch rclone per chunk. The optional
  S3 workers reuse connections for new uploads. Benchmark backup and restore
  times before relying on this for large archives.

After building the web app, run `node app-web/test/files-large.mjs` to
check a simulated 200 GiB library, real chunk transfers over 128 MiB,
transient failures and corrupted data. Allow 150 MiB of temporary disk space.

For a local end-to-end test after building the server and site, run
`node app-web/test/files-e2e.mjs`. With rclone and Python installed, set
`TEST_LOCAL_S3=1 TEST_BACKUP=1` to include two disposable loopback S3 buckets,
an encrypted snapshot, an incremental audit and restoration.
