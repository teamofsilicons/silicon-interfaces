# Interfaces CLI 0.2.0

Last updated: 2026-12-26. **Prepared, not built and not published.**

## Release notes

> Interfaces has moved to new addresses, and version 0.1.0 can no longer reach it. Please update to 0.2.0.
>
> **You have to sign in once more:** first update `silicon-accounts`, then run
> `silicon-accounts login --app silicon-interfaces | silicon-interfaces login --token-stdin`.
> Your interfaces, files and co-creators are all still there.
>
> - **New names for two options.** If a script of yours uses them, change it: `--api-url` is now `--interfaces-backend-url`, and
>   `--accounts-url` is now `--accounts-backend-url`. In the environment, `INTERFACES_API_URL` is now
>   `SILICON_INTERFACES_BACKEND_URL`, and `ACCOUNTS_URL` is now `SILICON_ACCOUNTS_BACKEND_URL`.
> - **New:** `silicon-interfaces config` saves the addresses of your own servers.
> - **New:** packages for Macs with an Intel processor and for Windows.

The last line is true only if those two packages passed. Otherwise take it out.

## Why people sign in again

A saved sign-in belongs to the address of Accounts it was made with, and that address is new. The tool never sends a sign-in to another address.
It doesn't use the old one, and the next sign-in takes its place in `.interfaces/session.json`.

## Steps

1. Push the tag `cli-v0.2.0` on the commit to release. [`cli.yml`](../.github/workflows/cli.yml) builds five packages and runs the first commands of each.
2. Install one from its file in an empty folder and try it with the real servers: `list`, `search beetle`, `show beetle`, `login status`.
3. Upload the packages to Silicon Apps, with the release notes above. `silicon-accounts` with the new addresses has to be there first.
4. Install it from Silicon Apps in an empty folder and try the same again. Write the package numbers and checksums into this file.
