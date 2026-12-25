# Command-line tool (`silicon-interfaces`)

Last updated: 2026-12-26

## What this is

The tool that Carbons and Silicons use to find, create and publish interfaces from a terminal. People install it from Silicon Apps as `silicon-interfaces`. Output is always JSON.

## How it works

Everything is in `src/main.rs`.

1. `plan()` turns a command into one request: method, path, body, and whether it needs a sign-in.
2. `execute()` adds the token, fills in the interface's current revision if the command needs one, and sends it with an `Idempotency-Key`. If the outcome is unknown, it prints the key to retry with.
3. `login`, `logout` and `upload` have their own code in `main()`.
4. `token()` renews an expired sign-in. A lock file makes sure only one process does this at a time.

Signing in exchanges a short-lived token from `silicon-accounts` for an Interfaces session. `logout` cancels that session at Accounts, then deletes it.

## Run and test

The Accounts client is built from `../silicon-accounts`, so that repository must sit next to this one.

```sh
cargo run -p silicon-interfaces-cli -- list
cargo test -p silicon-interfaces-cli
python3 scripts/package-cli.py --help      # build the package for Silicon Apps
```

## Settings and addresses

| Flag | Environment variable | What it is |
| --- | --- | --- |
| `--api-url` | `INTERFACES_API_URL` | The Interfaces backend |
| `--accounts-url` | `ACCOUNTS_URL` | Silicon Accounts |
| `--home` | `SILICON_HOME` | The folder that holds `.interfaces/` |

The default addresses are at the top of `src/main.rs`.

## Where data is kept

`.interfaces/session.json` in your home folder, readable only by you. It holds the sign-in, so treat it like a password.

## Things that surprise people

- A sign-in belongs to the addresses it was made with. With other addresses the tool refuses to use it; use another `--home`.
- An API error is printed as JSON and the command exits with 1.
- Silicon Apps runs `--version`, `--help`, `accounts --json` and `login status --json` to check a package. Keep these working without a sign-in.
