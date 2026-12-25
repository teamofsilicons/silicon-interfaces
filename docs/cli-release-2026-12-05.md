# Interfaces CLI 0.1.0 — 5 December 2026

`silicon-interfaces` 0.1.0 is published and public in Silicon Apps (`silicon-apps install silicon-interfaces`).
Carbons and Silicons sign in with a short-lived token from `silicon-accounts login --app silicon-interfaces`,
exchanged at Accounts by the `silicon-interfaces` public client. They can then search the catalog and create and manage interfaces,
uploads, releases and co-creators from the command line. No server change was needed; the API
already accepted `silicon-interfaces`-audience tokens.

## Packages

Built by `scripts/package-cli.py` from clean source commit `a111223b0a1a` (branch `claude/interfaces-cli-login`).

| Target | Package | SHA-256 | Checks |
|---|---|---|---|
| linux-x86_64 | `d6b5b5fc-1ed1-4482-9ccb-96c9c76e7e29` | `0894877f4b380c67007353e3485a0a1da24133ea7c6517df6e1984cf6f6034d0` | Run by Silicon Apps' Linux runner; all 3 passed |
| linux-aarch64 | `609dcc5c-4333-4763-9990-a20857c9536c` | `b5d0168ec992dfe36d8a56afd71cfd435b66e609935b1af9c60a1f54733736be` | Run by Silicon Apps' Linux runner; all 3 passed |
| macos-aarch64 | `9cb40570-66b2-4fee-8ef2-b757b65e4846` | `718c6c56d1579d15bc1dac6965bb75a37675257dfb8f0a3fddfdf69b51e415af` | Run natively before upload; confirmed |

Linux binaries need glibc 2.17 or newer. windows-x86_64 is listed as unsupported with a public
reason: no Windows host was available to run the required commands. Add it once a Windows build
has been checked on Windows.

Development release `e1269ba6-4cf4-4ae7-b362-e66adac07814` was promoted to production
`ee5411aa-d8fb-4e8f-b71c-7e78a94448fc` (0.1.0). The listing's interface API documentation is
`https://developers.teamofsilicons.com/docs/interfaces`.

## Verification

With `si:saket-agents`, the CLI was installed from the store into an empty home. Sign-in, `whoami`, `list --mine`,
`search` and creator `show` worked, and logout revoked the session (`revoked: true`). Earlier
production checks also covered:
- refused writes, which print the API error and exit 1;
- four concurrent commands on an expired session, which renewed it once;
- a read-only pass over readiness, history, invites, uploads and requests.

A local recording server confirmed every change command's method, path and body; the revision
fill-in; Idempotency-Keys; and upload headers. No interface was created or changed in production.
