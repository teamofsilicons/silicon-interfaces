#!/usr/bin/env python3
"""Create an immutable Interfaces ARM64 release from reviewed build inputs."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def arm64(path):
    with path.open("rb") as source:
        header = source.read(20)
    if len(header) != 20 or header[:4] != b"\x7fELF" or header[4:6] != b"\x02\x01" or int.from_bytes(header[18:20], "little") != 183:
        raise ValueError(f"{path.name} is not a 64-bit little-endian ARM ELF executable")


def extract_binary(archive, member, destination):
    with tarfile.open(archive) as bundle:
        entry = bundle.getmember(member)
        if not entry.isfile() or entry.size > 256 * 1024 * 1024:
            raise ValueError("Invalid executable in release input")
        source = bundle.extractfile(entry)
        if source is None:
            raise ValueError("Executable is missing from release input")
        with source, destination.open("wb") as out:
            shutil.copyfileobj(source, out)
    destination.chmod(0o755)
    arm64(destination)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("api", "node", "caddy"):
        parser.add_argument("--" + key, required=True, type=Path)
        parser.add_argument("--" + key + "-sha256", required=True)
    parser.add_argument("--interfaces-revision", required=True)
    parser.add_argument("--accounts-revision", required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    for revision in (args.interfaces_revision, args.accounts_revision):
        if not re.fullmatch(r"[0-9a-f]{40}", revision):
            parser.error("source revisions must be full Git commit IDs")
    for key in ("api", "node", "caddy"):
        expected = getattr(args, key + "_sha256")
        if not re.fullmatch(r"[0-9a-f]{64}", expected) or digest(getattr(args, key)) != expected:
            parser.error(f"{key} input checksum mismatch")
    arm64(args.api)
    args.output.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="interfaces-release-", dir=args.output) as temporary:
        stage = Path(temporary)
        (stage / "bin").mkdir()
        shutil.copyfile(args.api, stage / "bin/interfaces-api")
        (stage / "bin/interfaces-api").chmod(0o755)
        extract_binary(args.node, "node-v24.21.0-linux-arm64/bin/node", stage / "bin/node")
        extract_binary(args.caddy, "caddy", stage / "bin/caddy")
        shutil.copyfile(ROOT / "web/server.mjs", stage / "web-server.mjs")
        shutil.copytree(ROOT / "web/public", stage / "public", symlinks=False)
        for script in ("install.py", "backup.py"):
            shutil.copyfile(ROOT / "deploy" / script, stage / script)
        files = {str(path.relative_to(stage)): {"sha256": digest(path), "bytes": path.stat().st_size}
                 for path in sorted(stage.rglob("*")) if path.is_file()}
        manifest = {"format": 1, "interfaces_revision": args.interfaces_revision,
                    "accounts_revision": args.accounts_revision, "files": files}
        encoded = (json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n").encode()
        release_id = hashlib.sha256(encoded).hexdigest()
        (stage / "manifest.json").write_bytes(encoded)
        archive = args.output / f"{release_id}.tar.gz"
        if archive.exists():
            raise RuntimeError("Release archive already exists")
        with tarfile.open(archive, "x:gz") as target:
            for path in sorted(stage.iterdir()):
                target.add(path, arcname=path.name, recursive=True)
        print(json.dumps({"release_id": release_id, "sha256": digest(archive), "archive": str(archive)}, indent=2))


if __name__ == "__main__":
    main()
