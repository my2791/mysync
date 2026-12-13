"""Exercise the Alpine snapshot path with real rclone crypt and local storage."""
import hashlib
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile


script = Path(__file__).resolve().parents[1] / "files-backup.py"


def run(*args, fail=False):
    result = subprocess.run([sys.executable, script, *args], env=env, capture_output=True, text=True)
    if (result.returncode != 0) != fail:
        raise RuntimeError(result.stdout + result.stderr)
    return result.stdout.strip()


with tempfile.TemporaryDirectory(prefix="b") as folder:
    root = Path(folder)
    config = root / "rclone.conf"
    config.touch()
    password = subprocess.check_output(["rclone", "obscure", "disposable-test-only"], text=True).strip()
    env = dict(os.environ, RCLONE_CONFIG=str(config), RCLONE_CRYPT_PASSWORD=password,
               RCLONE_CRYPT_REMOTE=str(root / "b"), MYSYNC_OBJECTS_REMOTE=str(root / "primary"))
    env.pop("MYSYNC_DATA", None)
    db = root / "stage.sqlite"
    run("--snapshot", db, fail=True)
    assert not db.exists()
    block = b"test encrypted chunk"
    digest = hashlib.sha256(block).hexdigest()
    source = root / "primary" / "1" / digest
    source.parent.mkdir(parents=True)
    source.write_bytes(block)
    conn = sqlite3.connect(db)
    conn.execute("CREATE TABLE file_objects(user_id INTEGER, digest TEXT, bytes INTEGER)")
    conn.execute("INSERT INTO file_objects VALUES (1, ?, ?)", (digest, len(block)))
    conn.commit()
    conn.close()
    first = run("--snapshot", db).split()[-1]
    source.unlink()
    second = run("--snapshot", db, "--audit").split()[-1]
    assert first != second
    del env["MYSYNC_OBJECTS_REMOTE"]
    assert sorted(run("--list").splitlines()) == sorted([first, second])
    dest = root / "recovery"
    run("--restore", first, dest)
    assert (dest / "mysync.sqlite").read_bytes() == db.read_bytes()
    assert (dest / "objects" / "1" / digest).read_bytes() == block
    run("--restore", second, dest, fail=True)
    print("Staged backup, incremental audit, listing and isolated restore passed.")
