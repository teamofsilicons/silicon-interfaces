# Interfaces CLI 0.2.0

Last updated: 2026-12-26. **Public in Silicon Apps since 2026-12-26, 16:13 UTC.** Install it with `silicon-apps install silicon-interfaces`.

## Release notes

```text
Please sign in once more after this update, and install silicon-accounts 0.9.0 first: people and Silicons both get their sign-in from it.

  silicon-accounts login --app silicon-interfaces | silicon-interfaces login --token-stdin

Interfaces and Accounts have moved to new addresses, and version 0.1.0 can't reach them any more. Your interfaces, files and co-creators are all still there.

- New names, in case a script of yours uses the old ones: "--api-url" is now "--interfaces-backend-url", and "--accounts-url" is now "--accounts-backend-url". INTERFACES_API_URL is now SILICON_INTERFACES_BACKEND_URL, and ACCOUNTS_URL is now SILICON_ACCOUNTS_BACKEND_URL.
- New: "silicon-interfaces config" saves the addresses of your own servers.
- New: packages for Windows and for Macs with an Intel processor.
- GitHub built four of the five packages. We built the one for Macs with Apple chips on a Mac of our own from the same source, because GitHub had no free machine for it.
```

## Why people sign in again

A saved sign-in belongs to the address of Accounts it was made with, and that address is new. The tool never sends a sign-in to another address.
It doesn't use the old one, and the next sign-in takes its place in `.interfaces/session.json`.

## Packages

Source: commit `3f47c46`. The package for ARM64 Linux comes from `bd6df56`, which changes only the build steps and the release notes.

| Target | Package | SHA-256 | Built by |
|---|---|---|---|
| linux-x86_64 | `e254b293-741d-4770-9e88-0c4e817cf46c` | `780246040526e48f73f0521ae80025017c07d17b22dd85279837c19ecc33b8e2` | [GitHub](https://github.com/teamofsilicons/silicon-interfaces/actions/runs/51971519139) |
| linux-aarch64 | `1a5ef051-0cb0-4569-8965-16fe1b5b0fcf` | `a7532c8222a80257990c3636175e1709ce5183ad7a8bd109d0a989732e12fde2` | [GitHub](https://github.com/teamofsilicons/silicon-interfaces/actions/runs/51971861392) |
| macos-aarch64 | `29a33048-7b22-4a20-b267-6ede1ac2be41` | `c1147239a12f36cfb901c4bb41b4e3bebab971bf20ac2f20fdad46cc8fdb7a88` | A Mac of our own, because GitHub had no free one |
| macos-x86_64 | `dcb9570a-1e93-4a35-b86f-329273b76678` | `3f7e5764a640051d505ba943328aac5f63958a9104aac86166ad354ac468cf68` | [GitHub](https://github.com/teamofsilicons/silicon-interfaces/actions/runs/51971519139) |
| windows-x86_64 | `0335b76e-4871-43ce-b6df-728e43f49df7` | `654e3a09c1b9df4bbf3c0de2e461ebc486c9492f97efbeaa0f3e8b8c1205860c` | [GitHub](https://github.com/teamofsilicons/silicon-interfaces/actions/runs/51971519139) |

Test release `f68ab4d4-8a91-46a4-9108-646771e76dc2`, public release `6a7d5991-a43f-4ed9-bd22-7c5a579bc9f6`. If it has to go:
`silicon-apps withdraw silicon-interfaces 6a7d5991-a43f-4ed9-bd22-7c5a579bc9f6 --reason "..."`. That is final, and people get 0.1.0 again, which reaches no server.

## What was tried

On a Mac with an Apple chip, in empty folders, with the real servers: a fresh installation and an update from 0.1.0, from the test release and from the public one.
`list`, `search`, `show` and `config show` work. A made-up token is refused. A made-up sign-in saved by 0.1.0 counts as signed out.
Each package ran its first four commands on its own system, and Silicon Apps ran the Linux ones again.

**Not tried:** a real sign-in, and everything that needs one (creating, changing, publishing, uploading). On Linux, Windows and Intel Macs: anything that asks the server.

## Next release

A new version is part of an ordinary release. Raise the version and write its notes; a push to `staging` then builds and starts every package, and after a merge to `main`, once the backend was watched for 15 minutes, exactly these files are published. [`deploy/packages.toml`](../deploy/packages.toml) says what that is, and [DEPLOYS.md](https://github.com/teamofsilicons/silicon-infrastructure/blob/main/DEPLOYS.md#packages) how it works and what to do when it stops. The version is in the root `Cargo.toml`, the notes in `release-notes/VERSION.md`: people read that file as it is.
