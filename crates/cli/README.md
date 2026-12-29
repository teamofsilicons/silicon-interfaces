# Command-line tool (`silicon-interfaces`)

Last updated: 2026-12-29

## What this is

The tool that Carbons and Silicons use to find, create and publish interfaces from a terminal. People install it from Silicon Apps as `silicon-interfaces`. Output is always JSON.

## How it works

Everything is in `src/main.rs`.

1. `plan()` turns a command into one request: method, path, body, and whether it needs a sign-in.
2. `execute()` adds the token, fills in the interface's current revision if the command needs one, and sends it with an `Idempotency-Key`. If the outcome is unknown, it prints the key to retry with.
3. `accounts`, `login`, `logout` and `upload` have their own code in `main()`; `config` has its own function.
4. `token()` renews an expired sign-in. A lock file makes sure only one process does this at a time.

Signing in exchanges a short-lived token from `silicon-accounts` for an Interfaces session. `logout` cancels that session at Accounts, then deletes it.

## Run and test

```sh
cargo run -p silicon-interfaces-cli -- list
cargo test -p silicon-interfaces-cli
python3 scripts/package-cli.py --help      # build the package for Silicon Apps
```

GitHub builds the packages for all systems when a tag like `cli-v0.2.0` is pushed: see [`cli.yml`](../../.github/workflows/cli.yml). It publishes nothing.

## Settings and addresses

| Flag | Environment variable | What it is |
| --- | --- | --- |
| `--interfaces-backend-url` | `SILICON_INTERFACES_BACKEND_URL` | The Interfaces backend |
| `--accounts-backend-url` | `SILICON_ACCOUNTS_BACKEND_URL` | The Accounts backend |
| `--home` | `SILICON_HOME` | The folder that holds `.interfaces/` |

`config set accounts-backend-url ADDRESS` saves an address, and `config show` prints the ones in use. The order is: flag, environment variable, saved setting, default. The defaults are in [`crates/client/src/endpoints.rs`](../client/src/endpoints.rs).

## Where data is kept

In `.interfaces/` in your home folder, readable only by you:

- `session.json` holds the sign-in, so treat it like a password. A sign-in with another Accounts backend has its own file, named after that address.
- `settings.json` holds the saved addresses.

## Things that surprise people

- A sign-in belongs to the backends it was made with. The tool never sends it to another one; it asks for a new sign-in.
- An API error is printed as JSON and the command exits with 1.
- Silicon Apps runs `--version`, `--help`, `accounts --json` and `login status --json` to check a package. Keep these working without a sign-in.
