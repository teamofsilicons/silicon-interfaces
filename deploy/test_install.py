import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest

import install


def add(bundle, name, value):
    info = tarfile.TarInfo(name)
    info.size = len(value)
    bundle.addfile(info, io.BytesIO(value))


def fixture(path, *, attack=None, corrupt=False):
    files = {name: name.encode() for name in (
        "bin/interfaces-api", "bin/node", "bin/caddy", "web-server.mjs", "install.py", "backup.py", "public/site.css"
    )}
    manifest = {"format": 1, "interfaces_revision": "a" * 40, "accounts_revision": "b" * 40,
                "files": {name: {"bytes": len(value), "sha256": hashlib.sha256(value).hexdigest()} for name, value in files.items()}}
    encoded = (json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n").encode()
    release = hashlib.sha256(encoded).hexdigest()
    with tarfile.open(path, "w:gz") as bundle:
        add(bundle, "manifest.json", encoded)
        for name, value in files.items():
            add(bundle, name, b"modified" if corrupt and name == "bin/node" else value)
        if attack:
            add(bundle, attack, b"unexpected")
    return hashlib.sha256(path.read_bytes()).hexdigest(), release


class InstallerTest(unittest.TestCase):
    def test_verified_archive_extracts(self):
        with tempfile.TemporaryDirectory() as root:
            archive = Path(root) / "release.tar.gz"
            sha, release = fixture(archive)
            destination = Path(root) / "out"
            destination.mkdir()
            result = install.unpack(archive, sha, release, destination)
            self.assertEqual(result["format"], 1)
            self.assertEqual((destination / "public/site.css").read_bytes(), b"public/site.css")

    def test_refuses_corrupt_or_path_traversal_archives(self):
        with tempfile.TemporaryDirectory() as root:
            archive = Path(root) / "release.tar.gz"
            destination = Path(root) / "out"
            destination.mkdir()
            for options in ({"corrupt": True}, {"attack": "../escape"}):
                sha, release = fixture(archive, **options)
                with self.subTest(options=options), self.assertRaises(ValueError):
                    install.unpack(archive, sha, release, destination)
            self.assertFalse((Path(root) / "escape").exists())

    def test_environment_rejects_multiline_and_escapes_values(self):
        self.assertEqual(install.environment({"TOKEN": 'a"b\\c'}), 'TOKEN="a\\"b\\\\c"\n')
        with self.assertRaises(ValueError):
            install.environment({"TOKEN": "one\ntwo"})


if __name__ == "__main__":
    unittest.main()
