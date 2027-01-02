"""Private pipe from the object server. One persistent S3 client per active slot."""
import base64
import configparser
import hashlib
import os
import re
import sys
import signal
from urllib.parse import urlsplit

LIMIT = 4 * 1024 * 1024 + 41


def connect(remote):
    import boto3
    from botocore.config import Config

    if tuple(map(int, boto3.__version__.split(".")[:2])) < (1, 36):
        raise SystemExit("S3 worker requires boto3 1.36 or newer")
    name, destination = remote.split(":", 1)
    bucket, _, prefix = destination.partition("/")
    if not re.fullmatch(r"[a-z0-9.-]+", bucket) or (prefix and not re.fullmatch(r"[a-zA-Z0-9_./-]+", prefix)):
        raise SystemExit("S3 worker: invalid S3 destination")
    if any(part in (".", "..", "") for part in destination.split("/")):
        raise SystemExit("S3 worker: invalid prefix")
    config = configparser.RawConfigParser()
    with open(os.environ["RCLONE_CONFIG"], encoding="utf-8") as source:
        config.read_file(source)
    section = config[name]
    endpoint = section["endpoint"]
    url = urlsplit(endpoint)
    if (section["type"] != "s3" or url.scheme != "https" or not url.hostname or url.username
            or url.query or url.fragment or url.path not in ("", "/")):
        raise SystemExit("S3 worker: expected an HTTPS S3 endpoint")
    # Only plain S3 remotes with static credentials. Never silently drop
    # encryption, ACL, role or other storage options set on the remote.
    allowed = {"type", "provider", "access_key_id", "secret_access_key", "region",
               "endpoint", "no_check_bucket", "location_constraint", "env_auth", "acl"}
    if (set(section) - allowed or section.getboolean("env_auth", False)
            or section.get("acl", "") not in ("", "private")
            or not section["access_key_id"] or not section["secret_access_key"]):
        raise SystemExit("S3 worker: unsupported S3 configuration")
    client = boto3.client("s3", endpoint_url=endpoint, region_name=section["region"],
                          aws_access_key_id=section["access_key_id"],
                          aws_secret_access_key=section["secret_access_key"],
                          config=Config(signature_version="s3v4", s3={"addressing_style": "path"},
                                        request_checksum_calculation="when_required",
                                        connect_timeout=10, read_timeout=60, retries={"total_max_attempts": 2}))
    return client, bucket, prefix


def put(client, bucket, key, data):
    target = dict(Bucket=bucket, Key=key)
    checksum = base64.b64encode(hashlib.sha256(data).digest()).decode("ascii")
    try:
        result = client.put_object(**target, Body=data, ChecksumSHA256=checksum)
    except client.exceptions.ClientError as error:
        if error.response["Error"]["Code"] not in ("NotImplemented", "InvalidRequest", "InvalidArgument"):
            raise
        # Some compatible stores don't implement the optional checksum API.
        client.put_object(**target, Body=data)
        result = {}
    if result.get("ChecksumSHA256") is not None:
        if result["ChecksumSHA256"] != checksum:
            raise ValueError("checksum mismatch")
        # Check the persisted object independently of the PUT response.
        try:
            stored = client.head_object(**target, ChecksumMode="ENABLED")
        except client.exceptions.ClientError as error:
            # HEAD errors have no XML body, so botocore often uses the status as the code.
            if error.response["Error"]["Code"] not in ("400", "501", "NotImplemented", "InvalidRequest", "InvalidArgument"):
                raise
            stored = {}
        if stored.get("ChecksumSHA256") is not None:
            if stored["ChecksumSHA256"] != checksum or stored["ContentLength"] != len(data):
                raise ValueError("stored object mismatch")
            return b"C"
    # ETags, lengths and user metadata alone are not proof of integrity.
    body = client.get_object(**target)["Body"]
    try:
        if body.read(len(data) + 1) != data:
            raise ValueError("read-back mismatch")
    finally:
        body.close()
    return b"R"


def serve(client, bucket, prefix, source, output):
    while line := source.readline(128):
        signal.alarm(180)
        path, count = line.decode("ascii").split()
        size = int(count)
        if not re.fullmatch(r"[0-9]+/[0-9a-f]{64}", path) or not 41 < size <= LIMIT:
            raise ValueError("invalid request")
        data = source.read(size)
        if len(data) != size or hashlib.sha256(data).hexdigest() != path.split("/")[1]:
            raise ValueError("invalid data")
        key = f"{prefix}/{path}" if prefix else path
        output.write(put(client, bucket, key, data) + path.split("/")[1].encode("ascii"))
        output.flush()
        signal.alarm(0)


if __name__ == "__main__":
    try:
        signal.alarm(60)
        settings = connect(sys.argv[1])
        signal.alarm(0)
        serve(*settings, sys.stdin.buffer, sys.stdout.buffer)
    except Exception as error:
        # Exception messages can contain request details.
        print("S3 worker failed:", type(error).__name__, file=sys.stderr)
        sys.exit(1)
