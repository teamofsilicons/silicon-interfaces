#!/usr/bin/env python3
"""Back up the Interface registry followed by the upload files in the old folder.

Files since the move to S3 are only in the uploads bucket and not in this backup.

Run as root on the dedicated host. A completed S3 manifest is written last;
prefixes without one are incomplete and must not be used for restore.
The stable seal key remains separately protected in Secrets Manager.
"""

import argparse
import datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import uuid


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def archive_uploads(data, files, listing):
    data = data.resolve(strict=True)
    required = set()
    for raw in listing.splitlines():
        path = Path(raw)
        if path.is_symlink() or not path.is_file() or path.resolve().parent != data:
            raise RuntimeError("A committed upload is missing or outside the upload directory")
        required.add(path.name)
    included = set()
    with tarfile.open(files, "w") as archive:
        for path in sorted(data.iterdir()):
            try:
                uuid.UUID(path.name)
            except ValueError:
                continue  # Temporary .part files never belong to a committed row.
            if path.is_symlink() or not path.is_file():
                raise RuntimeError("Unexpected upload entry")
            archive.add(path, arcname=path.name, recursive=False)
            included.add(path.name)
    if not required.issubset(included):
        raise RuntimeError("The archive did not contain every committed upload")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bucket", required=True)
    parser.add_argument("--region", default="us-east-2")
    parser.add_argument("--data-dir", default="/var/lib/silicon-interfaces/uploads")
    parser.add_argument("--stage-dir", default="/var/lib/silicon-interfaces-backups")
    parser.add_argument("--lock-fd", type=int, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if os.geteuid() != 0:
        parser.error("run as root")
    if not re.fullmatch(r"[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]", args.bucket):
        parser.error("invalid bucket")
    lock_dir = Path("/run/silicon-interfaces")
    lock_dir.mkdir(mode=0o700, exist_ok=True)
    lock_path = lock_dir / "operation.lock"
    if args.lock_fd is None:
        lock_fd = os.open(lock_path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    else:
        lock_fd = args.lock_fd
        if not lock_path.exists() or os.fstat(lock_fd).st_ino != lock_path.stat().st_ino:
            raise RuntimeError("Invalid inherited operation lock")
    try:
        fcntl.flock(lock_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        raise RuntimeError("Another backup or installation is running") from None
    data = Path(args.data_dir)
    if not data.is_dir() or data.is_symlink():
        raise RuntimeError("Upload directory is missing or a symlink")
    data = data.resolve(strict=True)
    stage = Path(args.stage_dir)
    stage.mkdir(mode=0o700, parents=True, exist_ok=True)
    if stage.is_symlink() or stage.stat().st_uid != 0 or stage.stat().st_mode & 0o077:
        raise RuntimeError("Backup staging directory must be root-owned and private")
    os.umask(0o077)
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    prefix = f"backups/{stamp}-{uuid.uuid4().hex[:8]}"
    aws = ["aws", "--region", args.region, "s3", "cp", "--only-show-errors", "--checksum-algorithm", "SHA256"]
    with tempfile.TemporaryDirectory(prefix="interfaces-", dir=stage) as temporary:
        directory = Path(temporary)
        database = directory / "database.dump"
        files = directory / "uploads.tar"
        pg_env = {key: value for key, value in os.environ.items() if not key.startswith("PG")}
        with database.open("wb") as out:
            subprocess.run(["runuser", "-u", "postgres", "--", "pg_dump", "-Fc", "silicon_interfaces"], stdout=out, check=True, env=pg_env)

        # The dump's committed uploads were renamed before their DB commit and
        # are immutable. Query after the dump to detect missing current files;
        # the application does not remove committed uploads or their rows.
        listing = subprocess.check_output([
            "runuser", "-u", "postgres", "--", "psql", "-d", "silicon_interfaces",
            "-Atqc", "SELECT path FROM uploads WHERE path<>'' ORDER BY id",
        ], text=True, env=pg_env)
        archive_uploads(data, files, listing)

        entries = {}
        for path in (database, files):
            entries[path.name] = {"bytes": path.stat().st_size, "sha256": digest(path)}
            subprocess.run(aws + [str(path), f"s3://{args.bucket}/{prefix}/{path.name}"], check=True)
        manifest = directory / "manifest.json"
        manifest.write_text(json.dumps({"version": 1, "created_at": stamp, "database": "silicon_interfaces", "files": entries}, indent=2) + "\n")
        subprocess.run(aws + [str(manifest), f"s3://{args.bucket}/{prefix}/manifest.json"], check=True)
    print(f"Completed backup: s3://{args.bucket}/{prefix}/manifest.json")


if __name__ == "__main__":
    main()
