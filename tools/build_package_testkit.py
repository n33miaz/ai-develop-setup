"""Helpers shared by the packager tests."""

import hashlib
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "package"))
import build_package  # noqa: E402


FILES = {"bin/ads.exe": b"binary\x00bytes", "docs/readme.txt": b"hello\n", "empty.dat": b""}


def sha(data):
    return hashlib.sha256(data).hexdigest()


COMMIT = "89abcdef0123456789abcdef0123456789abcdef"
CREATED_AT = "2030-01-03T10:00:00Z"


# Paths the relpath contract allows but crates/launcher/src/verify.rs refuses.
LAUNCHER_REFUSED = (
    "bin//daemon", "bin/./daemon", "./daemon", "bin/", "bin/daemon.", "bin./daemon", "bin/con", "bin/nul.txt",
    "bin/aux.exe", "PRN", "con/readme.txt", "COM0", "com1.log", "bin/LpT9.x",
)


class PackageTestCase(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.source = self.root / "source"
        for name, data in FILES.items():
            path = self.source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)

    def make(self, name="out", version="0.1.0-dev.20261129.1+abc1234"):
        return build_package.build(self.source, version, self.root / name)
