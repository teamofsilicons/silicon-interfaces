#!/usr/bin/env python3
"""Install a reviewed Interfaces release on its dedicated AL2023 host.

Verify the archive hash before extracting this installer. DNS must already point
to the host before activation, so Caddy can obtain certificates. The installer
does not change DNS, create cloud resources, print secrets, or roll back a schema.
"""

import argparse
import fcntl
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import pwd
import re
import shlex
import stat
import subprocess
import tarfile
import tempfile
import time
import urllib.parse
import urllib.request

# The name this backend answers to.
HOST = "backend.interfaces.teamofsilicons.com"


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def run(*command, **kwargs):
    return subprocess.run(command, check=True, **kwargs)


def postgres_env(**overrides):
    return dict({key: value for key, value in os.environ.items() if not key.startswith("PG")}, **overrides)


def unpack(archive, expected_hash, release_id, destination):
    if digest(archive) != expected_hash:
        raise ValueError("Release archive checksum mismatch")
    with tarfile.open(archive) as bundle:
        members = bundle.getmembers()
        names = [member.name for member in members]
        if len(names) != len(set(names)):
            raise ValueError("Duplicate archive entries")
        for member in members:
            path = Path(member.name)
            if path.is_absolute() or ".." in path.parts or not (member.isfile() or member.isdir()):
                raise ValueError("Unsafe archive entry")
        manifest_member = bundle.getmember("manifest.json")
        if not manifest_member.isfile() or manifest_member.size > 1_000_000:
            raise ValueError("Invalid manifest")
        with bundle.extractfile(manifest_member) as source:
            encoded = source.read()
        if hashlib.sha256(encoded).hexdigest() != release_id:
            raise ValueError("Release manifest identity mismatch")
        manifest = json.loads(encoded)
        if (manifest.get("format") != 1 or not isinstance(manifest.get("files"), dict)
                or any(not re.fullmatch(r"[0-9a-f]{40}", manifest.get(key, "")) for key in ("interfaces_revision", "accounts_revision"))):
            raise ValueError("Invalid manifest format")
        regular = {member.name for member in members if member.isfile()} - {"manifest.json"}
        if regular != set(manifest["files"]):
            raise ValueError("Archive contents do not match the manifest")
        required = {"bin/interfaces-api", "bin/caddy", "install.py", "backup.py"}
        if not required.issubset(regular):
            raise ValueError("Release is missing required files")
        bundle.extractall(destination, filter="data")
    for name, detail in manifest["files"].items():
        path = destination / name
        if not isinstance(detail, dict) or path.stat().st_size != detail.get("bytes") or digest(path) != detail.get("sha256"):
            raise ValueError("A release file does not match its manifest")
    return manifest


def sql(query):
    return run("runuser", "-u", "postgres", "--", "psql", "-v", "ON_ERROR_STOP=1", "-At", input=query, text=True, capture_output=True, env=postgres_env()).stdout.strip()


def environment(values):
    lines = []
    for key, value in values.items():
        if not re.fullmatch(r"[A-Z_]+", key) or not isinstance(value, str) or any(c in value for c in "\n\r\0"):
            raise ValueError("Invalid environment value")
        lines.append(key + '="' + value.replace("\\", "\\\\").replace('"', '\\"') + '"\n')
    return "".join(lines)


def configure_cells_link(values, secret, prior, allow_change=False):
    """Carry the dedicated Cell link credential without silently rotating it."""
    token = secret.get("INTERFACES_CELLS_LINK_TOKEN")
    previous = prior.get("INTERFACES_CELLS_LINK_TOKEN")
    if token is not None and (
        not isinstance(token, str)
        or not re.fullmatch(r"[A-Za-z0-9_-]{32,512}", token)
        or token in (secret.get("ACCOUNTS_INTERNAL_TOKEN"), secret.get("INTERFACES_SEAL_KEY"))
    ):
        raise ValueError("Invalid dedicated Cell link credential")
    if previous is not None and token != previous and not allow_change:
        raise ValueError("Cell link credential changed; use the coordinated rotation procedure")
    result = dict(values)
    if token is not None:
        result["INTERFACES_CELLS_LINK_TOKEN"] = token
    return result


def site_token(secret):
    """The optional secret that lets the pages on Vercel name the visitor a request is for."""
    token = secret.get("INTERFACES_SITE_TOKEN")
    if token is None:
        return {}
    others = [value for key, value in secret.items() if key != "INTERFACES_SITE_TOKEN"]
    if not isinstance(token, str) or not re.fullmatch(r"[A-Za-z0-9_-]{32,512}", token) or token in others:
        raise ValueError("Invalid site token")
    return {"INTERFACES_SITE_TOKEN": token}


def caddyfile():
    """HTTPS for the backend. No pages: those are on Vercel."""
    return """{
    email lords@teamofsilicons.com
}
""" + HOST + """ {
    request_body {
        max_size 536870912
    }
    reverse_proxy 127.0.0.1:8670 {
        header_up X-Forwarded-For {remote_host}
    }
}
"""


def acquire_operation_lock(path, inherited=None, *, owner=0):
    """Acquire the exact lock file, optionally borrowing a caller-held FD."""
    path = Path(path)
    if inherited is not None and (not isinstance(inherited, int) or inherited < 3):
        raise ValueError("Invalid inherited operation lock")
    fd = inherited if inherited is not None else os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        entry = os.stat(path, follow_symlinks=False)
        opened = os.fstat(fd)
        if (not stat.S_ISREG(entry.st_mode) or not stat.S_ISREG(opened.st_mode)
                or entry.st_uid != owner or opened.st_uid != owner
                or stat.S_IMODE(entry.st_mode) != 0o600 or stat.S_IMODE(opened.st_mode) != 0o600
                or entry.st_nlink != 1 or opened.st_nlink != 1
                or (entry.st_dev, entry.st_ino) != (opened.st_dev, opened.st_ino)):
            raise ValueError("Unexpected operation lock identity")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("Another backup or installation is running") from None
        return fd
    except Exception:
        if inherited is None:
            os.close(fd)
        raise


def atomic_write(path, value, mode=0o644):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temp = tempfile.mkstemp(prefix=".interfaces-", dir=path.parent)
    try:
        os.fchmod(fd, mode)
        with os.fdopen(fd, "w") as out:
            out.write(value)
            out.flush()
            os.fsync(out.fileno())
        os.replace(temp, path)
    finally:
        if os.path.exists(temp):
            os.unlink(temp)


def service(description, user, executable, writable="", extra=""):
    return f"""[Unit]
Description={description}
After=network-online.target postgresql.service
Wants=network-online.target
[Service]
User={user}
Group={user}
{extra}ExecStart={executable}
Restart=on-failure
RestartSec=3
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
UMask=0077
{writable}[Install]
WantedBy=multi-user.target
"""


def as_service(binary, *arguments):
    """Run a command of the new release like the service itself: its user, its settings, no more rights."""
    run("systemd-run", "--wait", "--collect", "--quiet", "--property=User=interfaces-api", "--property=Group=interfaces-api",
        "--property=EnvironmentFile=/etc/silicon-interfaces/api.env", "--property=NoNewPrivileges=true",
        "--property=ProtectSystem=strict", "--property=ProtectHome=true", str(binary), *arguments)


def wait_health(url):
    for _ in range(45):
        try:
            with urllib.request.urlopen(url, timeout=3) as result:
                if result.status == 200:
                    return
        except Exception:
            pass
        time.sleep(2)
    raise RuntimeError("Local readiness failed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--release-id", required=True)
    parser.add_argument("--secret-arn", required=True)
    parser.add_argument("--bucket", required=True)
    parser.add_argument("--uploads-bucket", required=True, help="The bucket for uploaded files; the host's role must be allowed to use it")
    parser.add_argument("--region", default="us-east-2")
    parser.add_argument("--initialize-empty", action="store_true", help="Explicitly initialize a brand-new registry; never use for recovery")
    parser.add_argument("--allow-cells-link-token-change", action="store_true", help="Permit a coordinated Cell link credential rotation")
    parser.add_argument("--lock-fd", type=int, help="Borrow the already held operation lock from a reviewed launcher")
    args = parser.parse_args()
    if os.geteuid() != 0:
        parser.error("run as root")
    if not re.fullmatch(r"[0-9a-f]{64}", args.sha256) or not re.fullmatch(r"[0-9a-f]{64}", args.release_id):
        parser.error("invalid release digest")
    if any(not re.fullmatch(r"[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]", bucket) for bucket in (args.bucket, args.uploads_bucket)) or args.region != "us-east-2":
        parser.error("invalid bucket or region")
    if args.bucket == args.uploads_bucket:
        parser.error("backups and uploads need different buckets")
    if not args.secret_arn.startswith("arn:aws:secretsmanager:us-east-2:234951665042:secret:"):
        parser.error("invalid runtime secret ARN")
    os.umask(0o077)
    lock_dir = Path("/run/silicon-interfaces")
    lock_dir.mkdir(mode=0o700, exist_ok=True)
    parent = lock_dir.lstat()
    if not stat.S_ISDIR(parent.st_mode) or parent.st_uid != 0 or stat.S_IMODE(parent.st_mode) != 0o700:
        raise RuntimeError("Unexpected operation lock directory")
    lock_fd = acquire_operation_lock(lock_dir / "operation.lock", args.lock_fd)
    root = Path("/opt/silicon-interfaces")
    # User-data creates this directory private; the release contains no secrets
    # and must be traversable by the dedicated unprivileged service users.
    root.mkdir(mode=0o755, parents=True, exist_ok=True)
    root.chmod(0o755)
    releases = root / "releases"
    releases.mkdir(mode=0o755, parents=True, exist_ok=True)
    releases.chmod(0o755)
    release = releases / args.release_id
    if release.exists():
        raise RuntimeError("Release already exists; inspect the current host state")
    with tempfile.TemporaryDirectory(prefix=".stage-", dir=releases) as temporary:
        stage = Path(temporary)
        manifest = unpack(args.archive, args.sha256, args.release_id, stage)
        # Secret bytes stay in memory and root-only environment files. Never log subprocess output.
        try:
            raw = subprocess.check_output(["aws", "--region", args.region, "secretsmanager", "get-secret-value", "--secret-id", args.secret_arn, "--output", "json"], stderr=subprocess.DEVNULL)
            secret = json.loads(json.loads(raw)["SecretString"])
            database = secret["INTERFACES_DATABASE_URL"]
            token = secret["ACCOUNTS_INTERNAL_TOKEN"]
            seal = secret["INTERFACES_SEAL_KEY"]
        except Exception:
            raise RuntimeError("Could not load runtime secret") from None
        parts = urllib.parse.urlsplit(database)
        if (parts.scheme not in ("postgres", "postgresql") or parts.hostname not in ("localhost", "127.0.0.1") or parts.port not in (None, 5432)
                or parts.username != "interfaces" or not parts.password or parts.path != "/silicon_interfaces" or parts.query or parts.fragment
                or not re.fullmatch(r"[A-Za-z0-9_-]{32,}", urllib.parse.unquote(parts.password))
                or not isinstance(token, str) or not isinstance(seal, str) or len(token) < 32 or len(seal) < 32 or token == seal):
            raise ValueError("Invalid database, scoped bridge token or seal key")
        quota = int(secret.get("INTERFACES_UPLOAD_QUOTA_BYTES", str(10 * 1024**3)))
        try:
            developer_address = ipaddress.ip_address(secret.get("INTERFACES_DEVELOPER_PROXY_IP", "3.138.98.112"))
        except ValueError:
            raise ValueError("Invalid Developer proxy address") from None
        if not developer_address.is_global:
            raise ValueError("Developer proxy address must be public")
        developer_ip = str(developer_address)
        if quota < 512 * 1024**2:
            raise ValueError("Upload quota must be at least 512 MiB")
        # Where uploads were before they moved to the bucket. Nothing writes here any more.
        data = Path("/var/lib/silicon-interfaces/uploads")
        existing_env = Path("/etc/silicon-interfaces/api.env")
        prior = {}
        if existing_env.exists():
            for line in existing_env.read_text().splitlines():
                key, _, value = line.partition("=")
                parsed = shlex.split(value)
                if len(parsed) == 1:
                    prior[key] = parsed[0]
            if prior.get("INTERFACES_SEAL_KEY") != seal or prior.get("INTERFACES_DATABASE_URL") != database:
                raise RuntimeError("Seal key or database changed; use an explicit recovery procedure")
        # Validate before stopping any service or taking the pre-migration backup.
        cells_link = configure_cells_link({}, secret, prior, args.allow_cells_link_token_change)
        site = site_token(secret)
        run("cloud-init", "status", "--wait", stdout=subprocess.DEVNULL)
        for user in ("interfaces-api", "interfaces-caddy"):
            try:
                pwd.getpwnam(user)
            except KeyError:
                run("useradd", "--system", "--user-group", "--home-dir", "/var/lib/" + user, "--create-home", "--shell", "/sbin/nologin", user)
        pg_initialized = Path("/var/lib/pgsql/data/PG_VERSION").exists()
        if not pg_initialized:
            run("postgresql-setup", "--initdb", stdout=subprocess.DEVNULL)
            atomic_write("/var/lib/pgsql/data/pg_hba.conf", "local all all peer\nhost all all 127.0.0.1/32 scram-sha-256\nhost all all ::1/128 scram-sha-256\n", 0o600)
            run("chown", "postgres:postgres", "/var/lib/pgsql/data/pg_hba.conf")
        run("systemctl", "enable", "--now", "postgresql", stdout=subprocess.DEVNULL)
        has_db = sql("SELECT 1 FROM pg_database WHERE datname='silicon_interfaces'") == "1"
        if has_db:
            if args.initialize_empty:
                raise RuntimeError("The registry already exists; --initialize-empty is not valid")
            if sql("SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname='silicon_interfaces'") != "interfaces":
                raise RuntimeError("Unexpected database owner")
        else:
            if not args.initialize_empty:
                raise RuntimeError("Registry is absent; restore it or explicitly initialize a new registry")
            if sql("SELECT 1 FROM pg_roles WHERE rolname='interfaces'") == "1":
                raise RuntimeError("Database missing but its role already exists")
            if sql("SELECT count(*) FROM pg_database WHERE datname NOT IN ('postgres','template0','template1')") != "0":
                raise RuntimeError("Refusing initial installation on a host with other databases")
            password = urllib.parse.unquote(parts.password)
            sql("CREATE ROLE interfaces LOGIN PASSWORD '" + password.replace("'", "''") + "'")
            run("runuser", "-u", "postgres", "--", "createdb", "-O", "interfaces", "silicon_interfaces")
        # Verify that the saved credential works without ever adding it to a process argument.
        check_env = postgres_env(PGPASSWORD=urllib.parse.unquote(parts.password))
        run("psql", "-h", parts.hostname, "-U", "interfaces", "-d", "silicon_interfaces", "-Atqc", "SELECT 1", env=check_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if has_db:
            # Fence public traffic and all writers until the new database and
            # upload snapshot has completed; do not admit traffic mid-upgrade.
            run("systemctl", "stop", "interfaces-caddy", "interfaces-api")
            subprocess.run(["python3", str(stage / "backup.py"), "--bucket", args.bucket, "--region", args.region, "--lock-fd", str(lock_fd)], check=True, pass_fds=(lock_fd,))
        run("install", "-d", "-m", "750", "-o", "interfaces-api", "-g", "interfaces-api", str(data))
        Path("/etc/silicon-interfaces").mkdir(mode=0o700, parents=True, exist_ok=True)
        values = {
            "INTERFACES_DATABASE_URL": database, "INTERFACES_SEAL_KEY": seal,
            "ACCOUNTS_INTERNAL_TOKEN": token,
            "SILICON_INTERFACES_BACKEND_URL": "https://" + HOST,
            "INTERFACES_UPLOADS_BUCKET": args.uploads_bucket, "AWS_REGION": args.region, "INTERFACES_BIND": "127.0.0.1:8670",
            # Caddy on this host is the only proxy.
            "TRUSTED_PROXY_NETWORKS": "127.0.0.1/32,::1/128",
            "INTERFACES_UPLOAD_QUOTA_BYTES": str(quota),
            "INTERFACES_UPLOAD_CONCURRENCY": "4", "INTERFACES_UPLOAD_TIMEOUT_SECONDS": "900",
            "INTERFACES_DEVELOPER_PROXY_IP": developer_ip,
        }
        values.update(cells_link)
        values.update(site)
        atomic_write(existing_env, environment(values), 0o600)
        for path in stage.rglob("*"):
            path.chmod(0o755 if path.is_dir() or path.parent.name == "bin" else 0o644)
        stage.chmod(0o755)
        os.rename(stage, release)
        current = root / "current"
        if current.is_symlink():
            atomic_write(root / "previous-release", os.readlink(current) + "\n", 0o600)
        next_link = root / "current.next"
        next_link.unlink(missing_ok=True)
        next_link.symlink_to(release)
        os.replace(next_link, current)
        api_unit = service("Silicon Interfaces API", "interfaces-api", str(current / "bin/interfaces-api") + " serve",
                           extra="EnvironmentFile=/etc/silicon-interfaces/api.env\n")
        caddy_unit = service("Silicon Interfaces HTTPS", "interfaces-caddy", str(current / "bin/caddy") + " run --config /etc/silicon-interfaces-caddy/Caddyfile --adapter caddyfile",
                             "ReadWritePaths=/var/lib/interfaces-caddy\n", "Environment=HOME=/var/lib/interfaces-caddy\nAmbientCapabilities=CAP_NET_BIND_SERVICE\nCapabilityBoundingSet=CAP_NET_BIND_SERVICE\n")
        for name, content in (("interfaces-api", api_unit), ("interfaces-caddy", caddy_unit)):
            atomic_write("/etc/systemd/system/" + name + ".service", content)
        caddy_dir = Path("/etc/silicon-interfaces-caddy")
        caddy_dir.mkdir(mode=0o755, parents=True, exist_ok=True)
        caddy_dir.chmod(0o755)
        atomic_write("/etc/silicon-interfaces-caddy/Caddyfile", caddyfile())
        run(str(current / "bin/caddy"), "validate", "--config", "/etc/silicon-interfaces-caddy/Caddyfile", "--adapter", "caddyfile", stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        backup_unit = "[Unit]\nDescription=Back up Silicon Interfaces\n[Service]\nType=oneshot\nUser=root\nUMask=0077\nExecStart=/usr/bin/python3 /opt/silicon-interfaces/current/backup.py --bucket " + args.bucket + " --region " + args.region + "\n"
        timer = "[Unit]\nDescription=Daily Silicon Interfaces backup\n[Timer]\nOnCalendar=daily\nRandomizedDelaySec=15m\nPersistent=true\n[Install]\nWantedBy=timers.target\n"
        atomic_write("/etc/systemd/system/interfaces-backup.service", backup_unit)
        atomic_write("/etc/systemd/system/interfaces-backup.timer", timer)
        run("systemctl", "daemon-reload")
        run("systemctl", "enable", "interfaces-api")
        as_service(release / "bin/interfaces-api", "migrate")
        # Copies what is not in the bucket yet, and compares everything. It only reads the folder.
        as_service(release / "bin/interfaces-api", "move-data", "--from", str(data))
        run("systemctl", "restart", "interfaces-api")
        wait_health("http://127.0.0.1:8670/readyz")
        migrations = run("runuser", "-u", "postgres", "--", "psql", "-d", "silicon_interfaces", "-Atqc", "SELECT string_agg(version::text, ',' ORDER BY version) FROM _sqlx_migrations WHERE success", text=True, capture_output=True, env=postgres_env()).stdout.strip()
        subprocess.run(["python3", str(release / "backup.py"), "--bucket", args.bucket, "--region", args.region, "--lock-fd", str(lock_fd)], check=True, pass_fds=(lock_fd,))
        run("systemctl", "enable", "interfaces-caddy", "interfaces-backup.timer")
        run("systemctl", "restart", "interfaces-caddy")
        run("systemctl", "start", "interfaces-backup.timer")
        atomic_write(root / "deployment.json", json.dumps({"release_id": args.release_id, "archive_sha256": args.sha256, "interfaces_revision": manifest["interfaces_revision"], "accounts_revision": manifest["accounts_revision"], "migrations": migrations}, indent=2) + "\n", 0o600)
        print("Interfaces release installed; verify HTTPS, admission and an initial backup independently.")


if __name__ == "__main__":
    main()
