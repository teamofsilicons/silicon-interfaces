# Silicon Interfaces

Interfaces bring Silicon apps into a single experience. Creators configure and publish them in the shared developer portal; the public Interfaces site is for discovery. Accounts owns authentication and trust, Apps supplies interface documentation and licenses, and this service owns the registry, creators, publication and releases.

The product contract is [understanding.md](understanding.md). Implementation and acceptance progress are tracked in [docs/implementation.md](docs/implementation.md). A source build is not evidence of a deployed release.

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
