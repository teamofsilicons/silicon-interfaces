# Rust client (`silicon-interfaces-client`)

Last updated: 2026-12-26

## What this is

A small Rust library that sends requests to the Interfaces backend, and the one place for the addresses that the Rust code uses. The [command-line tool](../cli/README.md) uses both; the [backend](../server/README.md) uses the addresses. It is not published on crates.io.

## How it works

`src/endpoints.rs` holds the address of each backend and picks the one to use: the flag, the environment variable, the saved setting, then the default. It accepts only `https`, except for this computer.

The rest is in `src/lib.rs`. `Client::new(address)` keeps the backend's address and nothing else: each call takes the token it needs.

- `call()` returns the status and the JSON body, also when the backend refuses.
- `request()` returns only the body and turns a refusal into an error.
- `upload()` sends a file as it is read, with its name in `X-Filename`.
- `encode()` makes a value safe for an address or a header.

## Run and test

```sh
cargo test -p silicon-interfaces-client
```

It stores nothing.

## Things that surprise people

- Paths are given without `/v1/`; the client adds it.
- It does not retry. To retry a change safely, send the same `Idempotency-Key` again.
