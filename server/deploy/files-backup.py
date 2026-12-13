"""Incremental encrypted snapshots. Run as a separate scheduled job."""
import argparse
from contextlib import closing
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import subprocess
import tempfile


def rclone(*args):
    return subprocess.run(["rclone", *args], check=True, stdout=subprocess.PIPE).stdout


def checksum(data):
    return hashlib.sha256(data).hexdigest()


def inventory(db):
    with closing(sqlite3.connect(db)) as conn:
        if conn.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise ValueError("damaged SQLite snapshot")
        for user, digest, size in conn.execute("SELECT user_id,digest,bytes FROM file_objects"):
            if not re.fullmatch("[0-9a-f]{64}", digest) or not isinstance(user, int):
                raise ValueError("invalid inventory")
            yield f"{user}/{digest}", size


def backup(work, remote, audit, snapshot=None):
    source = os.environ.get("MYSYNC_OBJECTS_REMOTE") or os.environ["MYSYNC_OBJECTS"]
    if snapshot is None:
        if not Path(os.environ["MYSYNC_DATA"]).is_file():
            raise ValueError("missing source database")
        db = work / "mysync.sqlite"
        subprocess.run([os.environ.get("MYSYNC_BIN", "mysync"), "backup", db], check=True)
    else:
        # Native myos runs mysync outside the Alpine root containing Python.
        db = snapshot
        if not db.is_file() or not db.stat().st_size:
            raise ValueError("missing or empty staged snapshot")
    objects = remote + "/objects"
    rclone("mkdir", objects)
    index = {o["Path"]: o["Size"] for o in json.loads(rclone("lsjson", objects, "-R", "--files-only"))}
    # Never replace a backup object. Verify new data before and after transfer.
    for name, size in inventory(db):
        if name in index:
            if index[name] != size:
                raise ValueError("backup size mismatch: " + name)
            if not audit:
                continue
        else:
            block = rclone("cat", source + "/" + name)
            if len(block) != size or checksum(block) != name.split("/")[1]:
                raise ValueError("missing or damaged source: " + name)
            chunk = work / "chunk"
            chunk.write_bytes(block)
            rclone("copyto", chunk, objects + "/" + name, "--immutable")
        if checksum(rclone("cat", objects + "/" + name)) != name.split("/")[1]:
            raise ValueError("backup verification failed: " + name)
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ-") + secrets.token_hex(4)
    snapshot = remote + "/snapshots/" + stamp
    rclone("copyto", db, snapshot + "/mysync.sqlite", "--immutable")
    digest = checksum(db.read_bytes())
    if checksum(rclone("cat", snapshot + "/mysync.sqlite")) != digest:
        raise ValueError("backup database verification failed")
    marker = work / "complete"
    marker.write_text(digest, encoding="ascii")
    rclone("copyto", marker, snapshot + "/complete", "--immutable")
    print("Verified snapshot", stamp)


def restore(remote, stamp, dest):
    if not re.fullmatch(r"[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}", stamp):
        raise ValueError("invalid snapshot name")
    dest.mkdir(exist_ok=False)
    snapshot = remote + "/snapshots/" + stamp
    digest = rclone("cat", snapshot + "/complete").decode("ascii")
    db = dest / "pending.sqlite"
    rclone("copyto", snapshot + "/mysync.sqlite", db)
    if checksum(db.read_bytes()) != digest:
        raise ValueError("database verification failed")
    (dest / "objects").mkdir()
    for name, size in inventory(db):
        data = rclone("cat", remote + "/objects/" + name)
        if len(data) != size or checksum(data) != name.split("/")[1]:
            raise ValueError("damaged backup: " + name)
        path = dest / "objects" / name
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(data)
    db.rename(dest / "mysync.sqlite")
    print("Verified restore in", dest)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--audit", action="store_true", help="also read back every old chunk")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--snapshot", type=Path, help="fresh, closed output of mysync backup (never the live database)")
    mode.add_argument("--restore", nargs=2, metavar=("SNAPSHOT", "NEW_DIRECTORY"))
    mode.add_argument("--list", action="store_true", help="list snapshot IDs with completion markers")
    args = parser.parse_args()
    # Use a crypt overlay to protect the entire SQLite file, including server settings.
    if not os.environ.get("RCLONE_CRYPT_REMOTE") or not os.environ.get("RCLONE_CRYPT_PASSWORD"):
        parser.error("set RCLONE_CRYPT_REMOTE and RCLONE_CRYPT_PASSWORD for the independent backup")
    target = ":crypt:mysync"
    if args.list:
        markers = rclone("lsf", target + "/snapshots", "-R", "--files-only", "--include", "*/complete")
        for marker in sorted(markers.decode().splitlines()):
            if re.fullmatch(r"[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}/complete", marker):
                print(marker.split("/")[0])
    elif args.restore:
        restore(target, args.restore[0], Path(args.restore[1]))
    else:
        with tempfile.TemporaryDirectory() as folder:
            backup(Path(folder), target, args.audit, args.snapshot)
