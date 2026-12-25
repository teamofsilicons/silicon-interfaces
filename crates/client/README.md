# Rust client (`silicon-interfaces-client`)

Last updated: 2026-12-26

## What this is

A small Rust library that sends requests to the Interfaces backend. The [command-line tool](../cli/README.md) uses it. It is not published on crates.io.

## How it works

Everything is in `src/lib.rs`. `Client::new(address)` keeps the backend's address and nothing else: each call takes the token it needs.

- `call()` returns the status and the JSON body, also when the backend refuses.
- `request()` returns only the body and turns a refusal into an error.
- `upload()` sends a file as it is read, with its name in `X-Filename`.
- `encode()` makes a value safe for an address or a header.

## Run and test

```sh
cargo check -p silicon-interfaces-client
```

It has no tests of its own, no settings and no built-in address, and stores nothing.

## Things that surprise people

- Paths are given without `/v1/`; the client adds it.
- It does not retry. To retry a change safely, send the same `Idempotency-Key` again.
