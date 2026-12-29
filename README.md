# Silicon Interfaces

Last updated: 2026-12-29

Interfaces bring Silicon apps into a single experience. Creators configure and publish them in the shared developer portal; the public Interfaces site is for discovery. Accounts owns authentication and trust, Apps supplies interface documentation and licenses, and this service owns the registry, creators, publication and releases.

The product contract is [understanding.md](understanding.md). Implementation and acceptance progress are tracked in [docs/implementation.md](docs/implementation.md). A source build is not evidence of a deployed release.

## Where things are

| Folder | What it is |
| --- | --- |
| [`crates/server`](crates/server/README.md) | The backend: registry, sign-in checks, uploads |
| [`crates/core`](crates/core/README.md) | What an interface is and the rules for a valid one |
| [`crates/client`](crates/client/README.md) | Rust library that calls the backend |
| [`crates/cli`](crates/cli/README.md) | The `silicon-interfaces` command-line tool |
| [`web`](web/README.md) | The public catalog |
| [`deploy`](deploy/README.md) | The pods that production runs, and the tools for a server of our own |
| `migrations` | Database changes, applied in order by `interfaces-api migrate` |
| `scripts` | The local stack, acceptance checks and the command-line package |
| `vendor` | A copy of the shared publishing rules; see its `PROVENANCE.md` |

When you change code in a folder, update its README and its "Last updated" date.

## Command line

`silicon-interfaces list` and `show` need no sign-in. Signed in, Carbons and Silicons create and
manage interfaces, their co-creators and releases from the command line. The CLI exchanges a
short-lived token for an Interfaces session (the `silicon-interfaces` Accounts app is a public
client) and renews it on its own:

```sh
silicon-accounts login --app silicon-interfaces | silicon-interfaces login --token-stdin
silicon-interfaces whoami          # account, eligibility, pending creator invitations
silicon-interfaces search potato
silicon-interfaces create potato --name Potato --app write
silicon-interfaces upload potato logo.png --category image
silicon-interfaces publish potato
silicon-interfaces invite potato si:helper
```

There is a command for each management task (`--help` lists them), and changes fill in the
interface's current revision. `silicon-interfaces request` calls any route directly.

Use [local development](docs/development.md) for the isolated acceptance stack
and [service operation](docs/operations.md) for runtime configuration and recovery.

On GitHub, a pull request into `staging` and a push to it run the Rust tests ([`pod-server.yml`](.github/workflows/pod-server.yml))
and the tests of the finished image ([`backend.yml`](.github/workflows/backend.yml)). The web and deploy tests are in
[`ci.yml`](.github/workflows/ci.yml), which is started by hand (**Actions → Tests → Run workflow**).
