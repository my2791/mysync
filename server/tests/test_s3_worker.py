"""Protocol and integrity checks without a bucket or production credentials."""
import base64
import hashlib
import io
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
import s3_worker


class Storage:
    def __init__(self):
        self.objects = {}
        self.reads = 0
        self.checksum = True
        self.corrupt = False

    def put_object(self, Bucket, Key, Body, ChecksumSHA256):
        self.objects[Bucket, Key] = Body + b"!" if self.corrupt else Body
        return {"ChecksumSHA256": ChecksumSHA256}

    def head_object(self, Bucket, Key, ChecksumMode):
        body = self.objects[Bucket, Key]
        if not self.checksum:
            return {"ETag": "not-a-checksum"}
        return {"ContentLength": len(body),
                "ChecksumSHA256": base64.b64encode(hashlib.sha256(body).digest()).decode()}

    def get_object(self, Bucket, Key):
        self.reads += 1
        return {"Body": io.BytesIO(self.objects[Bucket, Key])}


class WorkerTests(unittest.TestCase):
    def test_reuse_and_framing(self):
        client = Storage()
        source, expected = bytearray(), bytearray()
        for data in (bytes(range(256)), b"z" * s3_worker.LIMIT):
            digest = hashlib.sha256(data).hexdigest()
            source.extend(f"7/{digest} {len(data)}\n".encode() + data)
            expected.extend(b"C" + digest.encode())
        output = io.BytesIO()
        s3_worker.serve(client, "bucket", "objects", io.BytesIO(source), output)
        self.assertEqual(output.getvalue(), expected)
        self.assertEqual(len(client.objects), 2)
        self.assertIn(("bucket", f"objects/7/{digest}"), client.objects)
        self.assertEqual(client.reads, 0)

    def test_readback_and_corruption(self):
        client = Storage()
        client.checksum = False
        self.assertEqual(s3_worker.put(client, "bucket", "key", b"sealed"), b"R")
        self.assertEqual(client.reads, 1)
        client.corrupt = True
        for client.checksum in (True, False):
            with self.assertRaises(ValueError):
                s3_worker.put(client, "bucket", "key", b"sealed")

    def test_bodyless_head_errors(self):
        class ClientError(Exception):
            def __init__(self, status):
                self.response = {"Error": {"Code": str(status)}, "ResponseMetadata": {"HTTPStatusCode": status}}

        client = Storage()
        client.exceptions = type("Exceptions", (), {"ClientError": ClientError})

        def refused(**kwargs):
            raise ClientError(status)

        client.head_object = refused
        for status in (400, 501):
            self.assertEqual(s3_worker.put(client, "bucket", "key", b"sealed"), b"R")
        self.assertEqual(client.reads, 2)
        status = 403
        with self.assertRaises(ClientError):
            s3_worker.put(client, "bucket", "key", b"sealed")
        self.assertEqual(client.reads, 2)

    def test_invalid_requests_never_write_or_ack(self):
        client = Storage()
        output = io.BytesIO()
        for path, size in (("../bad", 50), ("1/" + "a"*64, 50), ("1/" + "b"*64, 51),
                           ("1/" + "c"*64, s3_worker.LIMIT + 1)):
            source = io.BytesIO(f"{path} {size}\n".encode() + bytes(50))
            with self.assertRaises(ValueError):
                s3_worker.serve(client, "bucket", "objects", source, output)
        self.assertFalse(client.objects)
        self.assertFalse(output.getvalue())


if __name__ == "__main__":
    unittest.main()
