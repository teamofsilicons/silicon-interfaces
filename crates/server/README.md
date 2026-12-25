# Interfaces backend (`interfaces-api`)

Last updated: 2026-12-26

## What this is

The HTTP service that keeps the list of interfaces: who created them, how people sign in to them, their images and releases, and whether they are published. The public catalog in [`web`](../../web/README.md), the Developer site and the [command-line tool](../cli/README.md) call it. It serves JSON and uploaded files, no pages.

## How it works

1. `src/main.rs` reads the settings, connects to PostgreSQL, applies the files in `migrations/`, and starts the server and two background jobs.
2. `src/rate_limit.rs` counts requests per address: 120 a minute, or 12,000 for the Developer server and local callers.
3. For anything that needs a sign-in, `actor()` in `main.rs` checks the token's signature with the keys from Accounts, accepts only sessions made for `silicon-interfaces` or `developer`, and asks Accounts who it is. It then asks Organizations what the person may publish for a team.
4. `src/registry.rs` handles interfaces and `src/collaborators.rs` handles invitations. The rules for what is valid are in [`core`](../core/README.md).
5. Every change goes through `mutate()` in `registry.rs`. It saves the intended change first, sends it to Accounts, and only then makes it current. After a crash or a lost answer, the same request with the same `Idempotency-Key` finishes the change instead of repeating it.
6. `src/uploads.rs` reserves space, writes the file, checks it, then records it. A job removes unfinished files every minute.
7. `src/recovery.rs` tells Accounts, every five seconds if needed, that a new secret has been saved safely.

## Main addresses

There is no OpenAPI file. `silicon-interfaces request --help` lists every address for creators with its body.

| Address | What it does |
| --- | --- |
| `GET /health/ready` | Says whether the database answers |
| `GET /v1/interfaces`, `GET /v1/interfaces/{id}` | Published interfaces; no sign-in needed. `?mine=true` lists your own |
| `POST /v1/interfaces`, `PATCH` and `DELETE /v1/interfaces/{id}` | Create, change, delete. `/restore` works for 30 days |
| `POST /v1/interfaces/{id}/publish`, `/unpublish` | Show or hide it; `/readiness` says what is missing |
| `POST /v1/interfaces/{id}/uploads`, `/releases` | Add a file, then a release made of files |
| `GET /v1/interfaces/{id}/uploads/{upload}` | The file. Public only when a published listing uses it |
| `/v1/interfaces/{id}/invites`, `/v1/invites/{id}/accept`, `/decline` | Co-creators |
| `POST /v1/interfaces/{id}/rotate-secret` | A new secret, shown once |
| `GET /v1/me`, `GET /v1/organizations` | Who you are and what you may create |

## Run and test

The Accounts client is built from `../silicon-accounts`, so that repository must sit next to this one.

```sh
python3 scripts/dev.py database && python3 scripts/dev.py api   # the local stack, see docs/development.md
cargo test -p silicon-interfaces-server
INTERFACES_TEST_ADMIN_URL=postgres://postgres@127.0.0.1:5432/postgres \
  cargo test -p silicon-interfaces-server -- --include-ignored    # also the database tests
```

The database tests create and drop their own databases. Use a throwaway PostgreSQL server.

## Settings and addresses

[Service operation](../../docs/operations.md) explains the settings. The service does not start without `INTERFACES_DATABASE_URL`, `INTERFACES_SEAL_KEY` and `ACCOUNTS_INTERNAL_TOKEN`; the last two are secrets. `INTERFACES_ACCOUNTS_URL`, `INTERFACES_ORGANIZATIONS_URL` and `INTERFACES_PUBLIC_URL` are the addresses of Accounts, Organizations and this service. Their defaults are in `src/main.rs`.

## Where data is kept

- **PostgreSQL:** each interface is one JSON value in `interfaces.state`. `operations` holds changes in progress and their answers, encrypted with the seal key. `events` is the history.
- **`INTERFACES_DATA_DIR`:** the uploaded files, named by their ID.

## Things that surprise people

- A change must name the `revision` it starts from. An older one is refused, so nobody overwrites newer work.
- While a change waits for Accounts, other changes to that interface are refused. Send the same request again to finish it.
- Listings store the full address of each uploaded file, built from `INTERFACES_PUBLIC_URL` at the time. If that address changes, saved links must be moved too.
- Losing the seal key makes saved answers, including interrupted secret changes, unreadable.
- The Cell routes are off until Silicon Cloud exists; see [TODO.md](../../TODO.md).
