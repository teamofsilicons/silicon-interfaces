#!/usr/bin/env python3
"""Build a Silicon Apps package of the silicon-interfaces CLI for one target.

Linux targets are cross-built with cargo-zigbuild against glibc 2.17; Silicon Apps validates
them on Linux runners. A target matching this machine is built natively and its discovery
commands are run here first, as the store asks before an upload with --confirm-platform-checks.
"""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
APP = "silicon-interfaces"
TARGETS = {
    "linux-x86_64": "x86_64-unknown-linux-gnu",
    "linux-aarch64": "aarch64-unknown-linux-gnu",
    "macos-aarch64": "aarch64-apple-darwin",
    "macos-x86_64": "x86_64-apple-darwin",
    "windows-x86_64": "x86_64-pc-windows-msvc",
}


def native_target():
    system = {"Darwin": "macos", "Windows": "windows", "Linux": "linux"}.get(platform.system())
    machine = {"arm64": "aarch64", "aarch64": "aarch64", "AMD64": "x86_64", "x86_64": "x86_64"}.get(platform.machine())
    return f"{system}-{machine}"


def verify(binary, version):
    with tempfile.TemporaryDirectory(prefix="interfaces-discovery-") as home:
        env = {k: v for k, v in os.environ.items() if not k.startswith(("INTERFACES_", "SILICON_", "ACCOUNTS_"))}
        env["SILICON_HOME"] = home
        results = {}
        for command in [["--version"], ["--help"], ["accounts", "--json"], ["login", "status", "--json"]]:
            result = subprocess.run([str(binary), *command], env=env, text=True, encoding="utf-8",
                                    capture_output=True, check=True, timeout=15)
            results[" ".join(command)] = result.stdout
        assert version in results["--version"], "Executable version does not match package version."
        assert json.loads(results["accounts --json"]).get("app_id") == APP, "accounts --json names another app."
        assert json.loads(results["login status --json"]) == {"authenticated": False}, \
            "A clean home must report authenticated: false."
        return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=TARGETS, default=native_target())
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    args = parser.parse_args()
    target, triple = args.target, TARGETS[args.target]
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    if target.startswith("linux-"):
        build = ["cargo", "zigbuild", "--target", triple + ".2.17"]
    else:
        build = ["cargo", "build", "--target", triple]
    subprocess.run([*build, "--locked", "--release", "-p", "silicon-interfaces-cli"], cwd=ROOT, check=True)
    executable = APP + (".exe" if target.startswith("windows-") else "")
    binary = (ROOT / "target" / triple / "release" / executable).resolve(strict=True)
    results = verify(binary, version) if target == native_target() else None
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    archive = output / f"{APP}-{version}-{target}.tar.gz"
    manifest = (f"schema_version: 1\napp_id: {APP}\nversion: {version}\ncommand: {APP}\n"
                f"targets:\n  {target}:\n    binary: bin/{executable}\n")
    files = {"apps.yaml": (manifest.encode(), 0o644), f"bin/{executable}": (binary.read_bytes(), 0o755),
             "README.md": ((ROOT / "README.md").read_bytes(), 0o644)}
    # Deterministic archive: fixed order, times and owners.
    with archive.open("wb") as raw, gzip.GzipFile(fileobj=raw, mode="wb", filename="", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w", format=tarfile.USTAR_FORMAT) as bundle:
            for name, (body, mode) in sorted(files.items()):
                info = tarfile.TarInfo(name)
                info.size, info.mode, info.mtime = len(body), mode, 0
                info.uid, info.gid, info.uname, info.gname = 0, 0, "", ""
                bundle.addfile(info, io.BytesIO(body))
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    dirty = bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT, text=True).strip())
    evidence = {"target": target, "version": version, "source_commit": revision, "source_dirty": dirty,
                "sha256": digest, "native_verified": results is not None, "commands": results}
    archive.with_name(archive.name + ".verification.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps({k: evidence[k] for k in ("target", "sha256", "native_verified", "source_dirty")}))


if __name__ == "__main__":
    main()
