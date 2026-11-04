# Silicon Interfaces public catalog

The public discovery site is a server-rendered Node application. It reads only
published data from the Interfaces API. It does not sign visitors in or receive
management credentials. Creation and management are in the shared developer
portal.

Requires Node.js 20 or later. The checked-in server bundle in `public/ui.cjs`
and its stylesheet are self-contained, so running the site does not require a
package installation. Rebuild them after editing UI source with `npm ci` and
`npm run build:ui`.

```sh
INTERFACES_API_URL=http://127.0.0.1:8670 PORT=8671 npm start
npm run check
```

Open http://127.0.0.1:8671. The API base defaults to the local address above;
set `INTERFACES_API_URL=https://api.interfaces.teamofsilicons.com` in
production, and configure `HOST` and `PORT` for the server's listener. The
server fetches the API directly, so the browser does not need cross-origin
access. The service must return absolute asset URLs reachable by visitors.

The catalog cards, search field and button, platform badges and empty states
render the same vendored Silicon UI React components used in Developer. Navigation anchors use
the Button component's stylesheet while retaining native link semantics.
Components render on the server without hydration: search and links work with
native browser behavior, while Silicon UI's animated press and content-change
transitions are not active on this static catalog. Component provenance and
licenses are under `public/silicon-ui-licenses`.

Public listing URLs reject localhost names and literal private-network addresses by default
in both the registry and catalog. For an isolated local stack only, set
`INTERFACES_ALLOW_LOCAL_URLS=true` on both processes; `scripts/dev.py` does this
for its fixture stack. Sign-in callback and allowed-origin validation remains
separate and supports localhost for development without this setting.
This validation does not resolve external hostnames or inspect their redirects.

The app uses the locally hosted BDO Grotesk, Hedvig Letters Serif and Geist
Pixel fonts from Silicon Apps; their license files are in `public/fonts`.
