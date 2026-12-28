# Service operation

This repository is implemented and tested locally. The addresses below describe
the intended service configuration; they are not evidence of a deployed service.

## Runtime

Build the Rust workspace with `cargo build --release --workspace`. Run
`target/release/interfaces-api` with these environment variables supplied by the
deployment's secret/configuration manager:

| Variable | Purpose |
| --- | --- |
| `INTERFACES_DATABASE_URL` | PostgreSQL database for the registry. `interfaces-api migrate` applies the migrations; `serve` never does. |
| `SILICON_ACCOUNTS_BACKEND_URL` | Accounts backend, default `https://backend.accounts.teamofsilicons.com`. The issuer of session tokens is read from its `/.well-known/openid-configuration`. |
| `SILICON_ORGANIZATIONS_BACKEND_URL` | Organizations backend, default `https://backend.organizations.teamofsilicons.com`. |
| `ACCOUNTS_INTERNAL_TOKEN` | Shared internal-service credential accepted by Accounts. |
| `INTERFACES_SEAL_KEY` | Stable random secret of at least 32 characters used to encrypt operation results. |
| `SILICON_INTERFACES_BACKEND_URL` | This backend's own public address, used to construct upload/download URLs: `https://backend.interfaces.teamofsilicons.com` in production. |
| `INTERFACES_UPLOADS_BUCKET` | S3 bucket holding image and release bytes. Region and access come from the usual AWS settings. |
| `INTERFACES_S3_URL` | Only for tests: another address that speaks the language of S3. |
| `INTERFACES_DATABASE_CONNECTIONS` | Most database connections of one server, default 5. |
| `INTERFACES_THREADS` | Threads that do the work, default 2 (range 1–64). |
| `TRUSTED_PROXY_NETWORKS` | Networks of the proxies in front, separated by commas. Only they may name the visitor in `X-Forwarded-For`. Empty: nobody. |
| `INTERFACES_BIND` | Listener, default `0.0.0.0:8080`. |
| `INTERFACES_ALLOW_LOCAL_URLS` | Leave unset in production; only `true` enables local listing URLs in fixture stacks. |
| `INTERFACES_DEVELOPER_PROXY_IP` | Exact public source IP of the Developer host; gives that shared BFF a larger bounded request budget. Reverify it when the host changes. |
| `INTERFACES_SITE_TOKEN` | Optional secret of at least 32 characters, shared with the public catalog on Vercel. A request that carries it is counted against the visitor it names. |
| `INTERFACES_UPLOAD_QUOTA_BYTES` | Total committed and reserved upload bytes, default 10 GiB; minimum 512 MiB. |
| `INTERFACES_UPLOAD_CONCURRENCY` | Maximum simultaneous receiving/finalizing uploads across service instances, default 4 (range 1–64). |
| `INTERFACES_UPLOAD_TIMEOUT_SECONDS` | Total upload deadline, default 900 seconds (range 30–3600). |

`GET /healthz` says that the program runs. `GET /readyz` says whether it can work.
`GET /health/ready` is older and only checks that the database answers. The API
requires a Developer or Silicon Interfaces audience token for management and
validates it with the official Accounts client and live userinfo. The public
catalog does not receive management credentials.

Ordinary clients receive 120 requests per minute; the configured Developer host
and local callers have a larger 12,000-per-minute budget so a shared BFF does not
get a small shared quota. PostgreSQL counts over all servers. Each server counts
in memory first, and this count alone applies while the database can't count.
The visitor is the last address in `X-Forwarded-For` that is not in
`TRUSTED_PROXY_NETWORKS`; the proxy must add the address it sees to the end of
that header. The catalog runs on Vercel, whose addresses are shared and change,
so it names each visitor and proves itself with `INTERFACES_SITE_TOKEN`.

The backend serves no pages. The catalog runs on Vercel, or anywhere with
Node 20+ using `node web/server.mjs`; see [the catalog guide](../web/README.md).
Terminate the backend's public HTTPS at the deployment's reverse proxy and allow the intended upload sizes (10 MiB images, 512 MiB releases).

Public `GET /v1/interfaces` returns published entries only, in updated order,
with optional `q`, `limit` (1–100, default 50) and `offset` (0–100000). Its
`pagination` object contains `limit`, `offset` and `has_more`. Clients which
previously assumed an unbounded response must request subsequent pages. The CLI
offers `list --limit` and `list --offset`; the public site includes page links.
Search is a case-insensitive literal substring over ID, name and description.
Substring search can still scan published rows, so retain edge rate limiting.
All API replicas sharing the registry database must also share the same uploads
bucket. Upload reservations are coordinated in PostgreSQL before bytes are
accepted; requests without a length reserve the category maximum. Failed or
interrupted uploads free their slot at once and keep their reserved capacity for
five more minutes. Then the cleanup worker removes what they left in the bucket,
while retaining active and committed uploads. The service returns 429 when upload
slots are busy and 507 when the quota is used up. Committed uploads count toward
the quota even when unpublished.

## Coordinated release

Accounts, Apps, Cells, and the shared developer portal contain accompanying
source changes. Deploy compatible APIs and migrations before enabling their new
UI. The Developer BFF needs `SILICON_INTERFACES_BACKEND_URL` and `CELLS_API_URL`. Cells needs
its Accounts configuration and `CELLS_INTERFACES_URL`. The new Cells JS helper
and Accounts SDK methods must be released before documentation can describe
them as available in published packages.

Accounts maintains interface eligibility and reviewed requests independently
of app verification. Its operator guide is
`silicon-accounts/docs/operations/interface-eligibility.md`; use those controls
when granting verified or trusted eligibility. A request never grants itself.

Existing Apps rows deserialize the three interface metadata fields as null.
Their original publishing eligibility remains valid until creators supply
metadata. New apps require an interface API documentation URL for publishing.
No bulk rewrite of existing app descriptions or licenses is needed.

## Durable operations and recovery

Keep PostgreSQL, the uploads bucket, and the encryption key together in the
backup/restore plan. Losing the key prevents recovery of encrypted secret-bearing
responses; replacing it is not a routine restart operation.

Management writes use a stable `Idempotency-Key` and expected `revision`. The
registry reserves a proposed change before synchronizing it with Accounts. It
commits the encrypted result before acknowledging receipt to Accounts. An
uncertain network result leaves a pending operation that the original creator
can resume from the portal; the resume request also has a durable receipt.
Retries recover the original result instead of repeating secret rotation.

Do not delete an uncertain operation or manually advance a registry revision to
clear an error. Resolve the upstream problem and resume it. Creator changes and
secret receipt reads serialize against current ownership. Public listings
exclude unfinished drafts, authentication configuration, and trust kind.

Uploaded files stay private until their published interface references them in
its logo, cover, gallery, or releases. Unpublishing removes public listing and
download access while preserving the creator's configuration and files.

The bundled CLI currently supports public `list` and `show`; creation and
management are implemented in the shared developer portal and authenticated API.
