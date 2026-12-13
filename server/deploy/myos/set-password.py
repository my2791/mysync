"""Create a private rclone crypt password file without echoing input."""
import getpass
import os
from pathlib import Path
import subprocess
import sys
import warnings

warnings.simplefilter("error", getpass.GetPassWarning)
os.umask(0o077)
dest = Path(__file__).resolve().with_name("backup.pass")
if dest.exists():
    sys.exit("Keeping existing backup.pass")
password = getpass.getpass("Backup password from your recovery copy: ")
if not password or password != getpass.getpass("Repeat password: "):
    sys.exit("Empty password or mismatch")
data = subprocess.check_output(["rclone", "obscure", "-"], input=password.encode())
if not data.strip():
    sys.exit("rclone returned no password")
with dest.open("xb") as output:
    output.write(data)
print("Created backup.pass. Keep the original password separately.")
