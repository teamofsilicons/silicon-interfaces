import hashlib
import io
import json
import os
import fcntl
from pathlib import Path
import shlex
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

import install


def add(bundle, name, value):
    info = tarfile.TarInfo(name)
    info.size = len(value)
    bundle.addfile(info, io.BytesIO(value))


def fixture(path, *, attack=None, corrupt=False):
    files = {name: name.encode() for name in (
        "bin/interfaces-api", "bin/caddy", "install.py", "backup.py"
    )}
    manifest = {"format": 1, "interfaces_revision": "a" * 40, "accounts_revision": "b" * 40,
                "files": {name: {"bytes": len(value), "sha256": hashlib.sha256(value).hexdigest()} for name, value in files.items()}}
    encoded = (json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n").encode()
    release = hashlib.sha256(encoded).hexdigest()
    with tarfile.open(path, "w:gz") as bundle:
        add(bundle, "manifest.json", encoded)
        for name, value in files.items():
            add(bundle, name, b"modified" if corrupt and name == "bin/caddy" else value)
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
            self.assertEqual((destination / "bin/caddy").read_bytes(), b"bin/caddy")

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

    def test_cell_link_credential_reaches_runtime_and_cannot_silently_disappear(self):
        token = "fixture_" + "a" * 40
        secret = {"INTERFACES_CELLS_LINK_TOKEN": token,
                  "ACCOUNTS_INTERNAL_TOKEN": "b" * 40, "INTERFACES_SEAL_KEY": "c" * 40}
        values = install.configure_cells_link({"INTERFACES_BIND": "127.0.0.1:8670"}, secret, {})
        env = dict(line.split("=", 1) for line in install.environment(values).splitlines())
        self.assertEqual(shlex.split(env["INTERFACES_CELLS_LINK_TOKEN"]), [token])
        self.assertEqual(install.configure_cells_link({}, secret, {"INTERFACES_CELLS_LINK_TOKEN": token}),
                         {"INTERFACES_CELLS_LINK_TOKEN": token})
        with self.assertRaises(ValueError):
            install.configure_cells_link({}, {}, {"INTERFACES_CELLS_LINK_TOKEN": token})
        with self.assertRaises(ValueError):
            install.configure_cells_link({}, {"INTERFACES_CELLS_LINK_TOKEN": "d" * 40},
                                         {"INTERFACES_CELLS_LINK_TOKEN": token})
        self.assertEqual(install.configure_cells_link({}, {"INTERFACES_CELLS_LINK_TOKEN": "d" * 40},
                                                      {"INTERFACES_CELLS_LINK_TOKEN": token}, True),
                         {"INTERFACES_CELLS_LINK_TOKEN": "d" * 40})

    def test_cell_link_credential_is_independent_and_well_formed(self):
        self.assertEqual(install.configure_cells_link({"EXISTING": "value"}, {}, {}), {"EXISTING": "value"})
        for token in ("x" * 31, "x" * 513, "a" * 35 + "\n", "has spaces" * 5, 123):
            with self.subTest(token=token), self.assertRaises(ValueError):
                install.configure_cells_link({}, {"INTERFACES_CELLS_LINK_TOKEN": token}, {})
        for other in ("ACCOUNTS_INTERNAL_TOKEN", "INTERFACES_SEAL_KEY"):
            with self.subTest(other=other), self.assertRaises(ValueError):
                install.configure_cells_link({}, {"INTERFACES_CELLS_LINK_TOKEN": "x" * 40,
                                                   other: "x" * 40}, {})

    def test_commands_run_as_the_service_and_not_as_root(self):
        with mock.patch.object(install, "run") as run:
            install.as_service(Path("/release/bin/interfaces-api"), "move-data", "--from", "/old folder")
        command = run.call_args.args
        self.assertEqual(command[0], "systemd-run")
        self.assertIn("--wait", command)
        self.assertIn("--property=User=interfaces-api", command)
        self.assertEqual(command[-4:], ("/release/bin/interfaces-api", "move-data", "--from", "/old folder"))

    def test_caddy_answers_only_the_backend_name(self):
        config = install.caddyfile()
        self.assertEqual([line for line in config.splitlines() if "interfaces." in line],
                         ["backend.interfaces.teamofsilicons.com {"])
        self.assertEqual(config.count("reverse_proxy"), 1)

    def test_site_token_is_optional_distinct_and_well_formed(self):
        token = "fixture_" + "a" * 40
        self.assertEqual(install.site_token({}), {})
        self.assertEqual(install.site_token({"INTERFACES_SITE_TOKEN": token}), {"INTERFACES_SITE_TOKEN": token})
        for bad in ("x" * 31, "has spaces" * 5, 123):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                install.site_token({"INTERFACES_SITE_TOKEN": bad})
        with self.assertRaises(ValueError):
            install.site_token({"INTERFACES_SITE_TOKEN": token, "INTERFACES_SEAL_KEY": token})

    def test_borrowed_operation_lock_is_exact_and_exclusive(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "operation.lock"
            fd = install.acquire_operation_lock(path, owner=os.getuid())
            try:
                self.assertEqual(install.acquire_operation_lock(path, fd, owner=os.getuid()), fd)
                with self.assertRaises(RuntimeError):
                    install.acquire_operation_lock(path, owner=os.getuid())
                other = Path(root) / "other.lock"
                wrong = os.open(other, os.O_CREAT | os.O_RDWR, 0o600)
                try:
                    with self.assertRaises(ValueError):
                        install.acquire_operation_lock(path, wrong, owner=os.getuid())
                finally:
                    os.close(wrong)
            finally:
                fcntl.flock(fd, fcntl.LOCK_UN)
                os.close(fd)
            path.unlink()
            path.symlink_to(other)
            with self.assertRaises(OSError):
                install.acquire_operation_lock(path, owner=os.getuid())

    def test_lock_survives_exec_and_blocks_another_installer(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "operation.lock"
            fd = install.acquire_operation_lock(path, owner=os.getuid())
            try:
                code = ("import install,os,sys; "
                        "assert install.acquire_operation_lock(sys.argv[1],int(sys.argv[2]),owner=os.getuid())==int(sys.argv[2])")
                subprocess.run([sys.executable, "-c", code, str(path), str(fd)],
                               cwd=Path(install.__file__).parent, pass_fds=(fd,), check=True)
                with self.assertRaises(RuntimeError):
                    install.acquire_operation_lock(path, owner=os.getuid())
            finally:
                fcntl.flock(fd, fcntl.LOCK_UN)
                os.close(fd)


if __name__ == "__main__":
    unittest.main()
