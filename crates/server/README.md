# Interfaces backend (`interfaces-api`)

Last updated: 2026-12-29

## What this is

The HTTP service that keeps the list of interfaces: who created them, how people sign in to them, their images and releases, and whether they are published. The public catalog in [`web`](../../web/README.md), the Developer site and the [command-line tool](../cli/README.md) call it. It serves JSON and uploaded files, no pages.

## How it works

1. `src/main.rs` reads the command and the settings. `serve` starts the server and two background jobs, `migrate` applies the files in `migrations/`, and `move-data` copies files from an old server.
2. `src/rate_limit.rs` counts requests per visitor: 120 a minute, or 12,000 for callers on the same machine and the one address in `INTERFACES_DEVELOPER_PROXY_IP`. PostgreSQL counts for all servers together. Each server counts in memory first, so a flood does not reach the database, and this count still applies when the database can't count. The visitor is the last address in `X-Forwarded-For` that is not one of our proxies. The public site and the Developer site name their visitor and prove themselves with a shared secret.
3. For anything that needs a sign-in, `actor()` in `main.rs` checks the token's signature with the public keys of Accounts and its issuer against the one Accounts names in `/.well-known/openid-configuration`. `src/keys.rs` keeps the keys for five minutes, and looks for new ones when a token names an unknown key. Only sessions made for `silicon-interfaces` or `developer` are accepted. Then it asks Accounts who it is and Organizations what the person may publish for a team, both at the same time and on every request, so lost access counts at once.
4. `src/registry.rs` handles interfaces and `src/collaborators.rs` handles invitations. The rules for what is valid are in [`core`](../core/README.md).
5. Every change goes through `mutate()` in `registry.rs`. It saves the intended change first, sends it to Accounts, and only then makes it current. After a crash or a lost answer, the same request with the same `Idempotency-Key` finishes the change instead of repeating it.
6. `src/uploads.rs` reserves space, sends the file to S3 in parts of 8 MiB, asks again who may do this, and then saves the row in `uploads`. Nothing is written to disk. Every attempt writes its own object, and the row names the one that counts. A job removes the objects of unfinished attempts, every minute.
7. `src/recovery.rs` tells Accounts that a new secret has been saved safely. Saving one wakes it. It tries again after five seconds, and looks once a minute for what a stopped server left behind.
8. `src/health.rs` says whether the server can work, and stops it.

## Many servers at once

Any number of these servers can run beside each other, and each can stop at any moment. None keeps anything for itself: rows are in PostgreSQL and files in S3. In memory are only copies of the public keys and the issuer name of Accounts, the first count of requests, and which uploads run right now.

- **Timed work happens once.** A server claims one piece of work in the database for a limited time and does it without an open transaction. If it stops, another server takes the work over after that time.
- **Stopping.** After `SIGTERM`, `/readyz` says 503 and no timed work starts. For 3 seconds new requests are still answered, because the proxy needs a moment to notice. Running requests have 25 seconds from the signal. Then the server frees the slots of uploads that are cut off, and exits.
- **Database changes** are never made by `serve`. While the database is older than the program, `/readyz` and every request say 503. Run `migrate` first; two at once are safe.
- **Upload slots.** All servers share 4 slots. An upload shows every 20 seconds that it runs. A slot is free at once when the upload ends or the client goes away, and after a minute when the server was killed. An upload that sends nothing for a minute is ended.

## Main addresses

There is no OpenAPI file. `silicon-interfaces request --help` lists the addresses for creators with their bodies.

| Address | What it does |
| --- | --- |
| `GET /healthz`, `GET /health` | Says that the program runs. It asks nobody |
| `GET /readyz` | Says whether this server can work: the database answers and is up to date, and the server is not stopping |
| `GET /health/ready` | Older address: says whether the database answers |
| `GET /v1/interfaces`, `GET /v1/interfaces/{id}` | Published interfaces; no sign-in needed. `?mine=true` lists your own |
| `POST /v1/interfaces`, `PATCH` and `DELETE /v1/interfaces/{id}` | Create, change, delete. `/restore` works for 30 days |
| `POST /v1/interfaces/{id}/publish`, `/unpublish` | Show or hide it; `/readiness` says what is missing |
| `POST /v1/interfaces/{id}/uploads`, `/releases` | Add a file, then a release made of files |
| `GET /v1/interfaces/{id}/uploads/{upload}` | The file. Public only when a published listing uses it |
| `/v1/interfaces/{id}/invites`, `/v1/invites/{id}/accept`, `/decline` | Co-creators |
| `POST /v1/interfaces/{id}/rotate-secret` | A new secret, shown once |
| `GET /v1/me`, `GET /v1/organizations` | Who you are and what you may create |

## Run and test

```sh
python3 scripts/dev.py database && python3 scripts/dev.py api   # the local stack, see docs/development.md
cargo test -p silicon-interfaces-server
# also the database tests, with a throwaway PostgreSQL in Docker
deploy/pods/with-services.sh cargo test -p silicon-interfaces-server -- --include-ignored
```

## Settings and addresses

[`.env.example`](.env.example) lists all settings with their meaning; [Service operation](../../docs/operations.md) explains some of them further. The server does not start without `INTERFACES_DATABASE_URL`, `INTERFACES_UPLOADS_BUCKET`, `INTERFACES_SEAL_KEY`, `ACCOUNTS_INTERNAL_TOKEN` and its own address, `SILICON_INTERFACES_BACKEND_URL`. The addresses of Accounts and Organizations have defaults, in [`crates/client/src/endpoints.rs`](../client/src/endpoints.rs).

**`INTERFACES_SEAL_KEY` must stay the same value for ever, also after a move to other servers.** Saved answers are encrypted with it.

On the bucket the server needs `s3:GetObject`, `s3:PutObject`, `s3:DeleteObject` and `s3:AbortMultipartUpload` for `uploads/*`, and `s3:ListBucket` and `s3:ListBucketMultipartUploads`. It uses the normal AWS sign-in of the place where it runs.

## Where data is kept

- **PostgreSQL:** each interface is one JSON value in `interfaces.state`. `operations` holds changes in progress and their answers, encrypted with the seal key. `events` is the history.
- **S3 bucket `INTERFACES_UPLOADS_BUCKET`:** the uploaded files. `uploads.object` is the name of a file's object. The older column `uploads.path` is where the file was on the old server's disk; nothing reads it except `move-data`.

## Move files from an old server

Older versions kept the uploaded files in a folder on the server. Copy the database first, then run:

```sh
interfaces-api migrate
interfaces-api move-data --from /copy/of/the/old/folder
```

It needs only the database, the bucket and AWS access. It reads the folder and never changes it. For
every row in `uploads` without an object it finds the file by the last part of `path`, compares size
and SHA-256 with the row, copies the file, reads the copy back, compares again, and only then saves the
object's name. At the end it compares all files in the bucket with all rows, and logs the counts, the
total size and a checksum over everything.

- It stops with an error at the first difference. Solve it and run it again: finished files are not copied twice.
- Missing files are listed first, and nothing is copied while one is missing. If a file is really lost,
  name it: `--without UPLOAD_ID`.
- Files that no row knows are listed and not copied.

## Things that surprise people

- Behind a proxy without `TRUSTED_PROXY_NETWORKS`, all visitors count as one and share 120 requests a minute.
- A change must name the `revision` it starts from. An older one is refused, so nobody overwrites newer work.
- While a change waits for Accounts, other changes to that interface are refused. Send the same request again to finish it.
- Listings store the full address of each uploaded file, and copies of their creators' profile photo links. Some name the addresses of before December 2026. Saved rows are never rewritten: `src/links.rs` gives an old link today's address when a row is read. Accounts keeps its own copies of logo links.
- A finished upload can't be removed by the clean-up: the row is saved only while the attempt still holds its reservation, and the clean-up takes the reservation first.
- Losing or changing the seal key makes saved answers, including interrupted secret changes, unreadable.
- The Cell routes are off until Silicon Cloud exists; see [TODO.md](../../TODO.md).
