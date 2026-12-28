# A server of our own

Last updated: 2026-12-29

## What this is

The tools that put the backend on its own AWS server, and back it up. A person runs
them; nothing here runs by itself except the daily backup. Production does not use
them: it runs the backend as pods, see [`pods`](pods/README.md) and [`pod.yaml`](pod.yaml),
and the pages on Vercel, see [the catalog guide](../web/README.md).

| File | What it does |
| --- | --- |
| `stack.json` | The AWS server, disk, fixed IP, permissions and backup bucket |
| `package.py` | Packs the built backend and Caddy into one release file with checksums |
| `install.py` | Runs on the server: checks the release, backs up, installs, starts and checks the services |
| `backup.py` | Saves the database, then the uploaded files in the old folder, then a list of checksums |
| `dns.py` | Shows, and with `--apply` adds, the backend's DNS record. It changes no other record |
| `pod.yaml`, `pods` | What production runs, and its tests |

**How it runs:** Caddy receives HTTPS and passes requests to the backend on port 8670,
which listens only on the server itself.

**Test:** `cd deploy && python3 -m unittest`. The tests touch no AWS or DNS.

**Addresses:** in `install.py` (the name Caddy answers to), `dns.py` and the outputs
of `stack.json`.

**Where data is kept:** the database on the server's disk, uploaded files in the
bucket named with `--uploads-bucket`, and backups in the stack's bucket. The old folder
`/var/lib/silicon-interfaces/uploads` stays as it is; nothing writes to it. Secrets are in
AWS Secrets Manager; the server's copy is in `/etc/silicon-interfaces`, readable only by root.

**Things that surprise people:**

- A backup without its checksum list is incomplete. Do not restore from it.
- The installer never goes back by itself. After a failed upgrade, read "Backups and
  recovery" before doing anything.
- The backup does not contain the uploads bucket. Protect it with its own versions or copies.
- The stack's role may not use the uploads bucket by itself. [The server's README](../crates/server/README.md)
  lists the permissions it needs.

The rest of this file is the full procedure.

This directory prepares a **dedicated** ARM64 Amazon Linux 2023 host for the
registry's backend. The pages are on Vercel; see
[the catalog guide](../web/README.md). Accounts, Apps and Developer releases must be
coordinated.

## Before provisioning

1. Verify the AWS account `234951665042`, profile `silicon-production`, region
   `us-east-2`, the current infrastructure and an approved AL2023 ARM64 AMI.
   Review `stack.json` and its change set. It creates an instance, encrypted
   retained root volume, fixed IP, an SSM-only role and a private, versioned,
   encrypted release/backup bucket. Review ongoing costs and alarms. Point no
   DNS records at a candidate that is not ready to be installed.
2. Create a dedicated runtime Secrets Manager secret accessible only to this
   instance role. It contains `INTERFACES_DATABASE_URL` (a local PostgreSQL URL
   for user `interfaces` and database `silicon_interfaces`; use a random
   32-plus-character URL-safe password), `INTERFACES_SEAL_KEY` (a distinct,
   durable 32-plus-character random value), and `ACCOUNTS_INTERNAL_TOKEN`. The
   last value is the **Interfaces-scoped** bridge token configured as
   `ACCOUNTS_INTERFACES_INTERNAL_TOKEN` on Accounts, never the broader Apps sync
   token. Cells is off, see [TODO.md](../TODO.md). To enable the Cell broker, also set a separate, randomly generated
   `INTERFACES_CELLS_LINK_TOKEN` (32–512 URL-safe characters) to the same value
   as the protected `CELLS_INTERFACES_LINK_TOKEN` in the Cells runtime secret.
   This dedicated credential must differ from the Accounts bridge token and the
   Interface seal key. Provision it privately on both services and verify the
   coordinated release before enabling the Developer Cell gate. Subsequent
   installations refuse to silently remove or replace a configured credential;
   `--allow-cells-link-token-change` is for a planned, coordinated rotation on
   both services. Optionally set `INTERFACES_UPLOAD_QUOTA_BYTES`; the default is 10 GiB.
   Set `INTERFACES_SITE_TOKEN` (32–512 URL-safe characters, different from every
   other value) to the same value as in the Vercel projects of the pages and of
   Developer, so the backend counts their visitors separately.
   `INTERFACES_DEVELOPER_PROXY_IP` is the one address that may make 12,000 requests
   a minute. The installer sets `3.138.98.112` when the secret has none. Developer
   runs on Vercel, which has no fixed address, so set an address of our own here,
   never one that somebody else could get.
   Generate and transfer values privately, never in command arguments, logs or
   checked-in files. Preserve the seal key and its secret version independently
   of registry backups; replacing it prevents recovery of encrypted receipts.
3. The installer requires a quota of at least 512 MiB. The initial 100 GiB retained volume leaves space for
   PostgreSQL, the old upload folder, a full temporary backup, operating system and
   headroom. Uploads are in the bucket and take no disk. Monitor the free disk. This stack runs **one**
   replica.
4. Test changes, freeze the exact Interfaces source revision, and compile the
   ARM64 API with `--locked` and the migration files. The Accounts client comes
   from crates.io at the version in `Cargo.lock`; for `--accounts-revision`, pass
   the commit in that package's `.cargo_vcs_info.json`. Independently verify
   the upstream Caddy 2.11.7 archive checksum. Keep a record of the
   source/build relationship:
   `package.py` checks the supplied input checksums and records revision IDs,
   but does not itself prove which source produced a binary.

## Package, DNS and install

```sh
python3 deploy/package.py \
  --api /reviewed/interfaces-api --api-sha256 API_SHA256 \
  --caddy /reviewed/caddy_2.11.7_linux_arm64.tar.gz --caddy-sha256 CADDY_SHA256 \
  --interfaces-revision FULL_GIT_COMMIT --accounts-revision FULL_GIT_COMMIT \
  --output .dev/production
```

The receipt reports a content-derived release ID and the archive SHA-256.
Upload the immutable archive under the stack bucket's `releases/` prefix. Verify
the exact uploaded object and SHA-256 before copying it to the host. Reusing a
release ID with different files is prohibited.

`deploy/dns.py --public-ip STACK_ELASTIC_IP --client-ip ALLOWLISTED_PUBLIC_IP`
reads and snapshots the live Namecheap zone without changes. It stops when
`backend.interfaces` already points somewhere else, as it does while production runs as
pods. Review the A-record
addition (`backend.interfaces`) and preserve every unrelated record and the mail
mode. The helper does not touch `interfaces`: point it at Vercel with the record
that the Vercel project shows. Add `--apply` only after the host/IP and zone snapshot are
confirmed; the helper rereads immediately before writing and verifies afterward.
Namecheap replaces the entire zone and has no compare-and-swap: do not run
concurrent DNS writers, and inspect the actual zone after any uncertain result.

After the name resolves to that IP, use SSM to retrieve the archive on the
host. Verify its independently retained SHA-256 **before** extracting its
`install.py`. Execute that reviewed installer as root:

```sh
python3 install.py --archive /private/release.tar.gz --sha256 ARCHIVE_SHA256 \
  --release-id RELEASE_ID --secret-arn RUNTIME_SECRET_ARN --bucket STACK_BUCKET \
  --uploads-bucket UPLOADS_BUCKET \
  --initialize-empty
```

`--initialize-empty` is only for the first, intentionally empty registry. The
installer refuses to initialize a missing DB without it and refuses that flag
when a DB already exists. On upgrade omit it. The installer validates the
archive and secret structure, locks against simultaneous backups/installs,
stops existing application writers before a pre-migration backup, runs `migrate`
and `move-data` of the new release, starts the new API, takes an initial
backup, then starts Caddy and the daily backup timer. The API and Caddy
run as different unprivileged users. Caddy serves the backend's name; app and
database listeners remain private. It does not configure Accounts or the
other services, create DNS records, publish packages, or verify a real-user
sign-in. Check systemd readiness, public certificates, local and public health,
the pages on Vercel, authenticated Developer creation and signing in before calling the
release live. Verify actual archive hashes and the running executable rather
than relying on a health endpoint alone.

A reviewed launcher may hold `/run/silicon-interfaces/operation.lock` through
its final live-release check and pass that same open descriptor with `--lock-fd`.
The installer validates the root-owned lock file's identity and permissions and
rechecks its exclusive lock before doing any installation work. This avoids a
gap between a launcher's check and the installer's lock acquisition. Without
`--lock-fd`, the installer acquires the same lock itself.

## Backups and recovery

The backup takes a PostgreSQL custom dump first, then copies the files of the old
upload folder into a tar file. Files in the uploads bucket are not in it. The API
does not delete or change committed files. A SHA-256
manifest is uploaded last; a prefix without it is incomplete. Backups run daily
and use private local staging. Current objects expire after 30 days, noncurrent
versions after one additional day, and incomplete multipart uploads after one
day; S3 lifecycle deletion is asynchronous. Restore drills must download the
manifest, dump and tar and compare every byte count/hash before use. Restore the
same durable seal key separately. Stop writers, restore to a new PostgreSQL
database and old upload folder, validate schema and referenced files, then perform
an explicit controlled cutover. Never use an incomplete backup.

Retaining a terminated instance's EBS root volume does **not** automatically
attach it to a replacement instance. A stack replacement may also move its IP.
Fence admission and deliberately reattach or restore the old registry and upload
folder before starting the replacement; do not pass `--initialize-empty` in a
recovery. Retain the previous volume until the restored system is verified.

The installer runs the new API's `migrate` before it starts. If an upgrade fails after a
migration, do not automatically start older code or restore only one of the DB,
old upload folder and seal key. Inspect the current release, schema, services
and last complete backup; choose a reviewed forward fix or coordinated restore.
The installer deliberately leaves a failed switch for inspection, and refuses
to overwrite an already-staged release. An initial failure after database
creation also requires inspection before retrying; do not erase the database
merely to make initialization succeed.
