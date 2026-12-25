# Interface rules (`silicon-interfaces-core`)

Last updated: 2026-12-26

## What this is

The definition of an interface and the rules for a valid one. It knows nothing about HTTP or databases. Only the [backend](../server/README.md) uses it.

## How it works

- `src/lib.rs` defines `Interface` and what belongs to it: creators, releases, links and the Cell connection.
  - `validate()` runs before anything is saved.
  - `readiness()` lists what is still missing before publishing.
  - `has_permission()` and `visible()` decide who may change or see an interface. Team rules come from `vendor/silicon-publishing-policy`.
  - `public_view_filtered()` is what everyone may see. It leaves out all sign-in settings and any link to a local or private address.
- `src/signin.rs` checks the sign-in settings and refuses fields that would store a provider's password or key. Accounts checks their meaning.

## Run and test

```sh
cargo test -p silicon-interfaces-core
```

It has no settings, calls no addresses and stores nothing.

## Things that surprise people

- `Interface` is stored as JSON exactly as defined here. A new field must be optional or have `#[serde(default)]`, or interfaces saved earlier can no longer be read.
- A new field stays private until you add it to `public_view()`.
- `vendor/silicon-publishing-policy` is a copy that several products share. Change it in its source first; see its `PROVENANCE.md`.
