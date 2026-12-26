# Silicon Interfaces public catalog

Last updated: 2026-12-26

## What this is

The site where anyone can browse published interfaces. It is a small Node server
that builds each page itself. It reads only published data from the
[Interfaces backend](../crates/server/README.md). It does not sign visitors in or
receive management credentials. Creation and management are on the Developer site.

## How it works

Everything is in `server.mjs`.

1. `handle()` receives every request. It allows only `GET` and `HEAD`, and serves
   the two stylesheets and four fonts from a fixed list.
2. For pages, it allows 120 requests a minute per visitor.
3. `/` asks the backend for 24 interfaces at a time, with the search text if there
   is one. `/interfaces/ID` asks for one interface.
4. `renderCatalog()` and `renderDetail()` build the HTML. All text is escaped, and
   `safeUrl()` drops any link that is not a public `https` address.
5. If the backend does not answer within eight seconds, the visitor sees a page
   that says so, with status 503.

The site stores nothing.

## Run and test

Requires Node.js 20 or later. The checked-in server bundle in `public/ui.cjs`
and its stylesheet are self-contained, so running the site does not require a
package installation. Rebuild them after editing UI source with `npm ci` and
`npm run build:ui`.

```sh
INTERFACES_API_URL=http://127.0.0.1:8670 PORT=8671 npm start
npm run check
```

Open http://127.0.0.1:8671.

## Settings and addresses

The addresses are read at the top of `server.mjs`. `DEVELOPER_URL` is the
Developer site that "Create an interface" links to.

`INTERFACES_API_URL` is the backend, by default `http://127.0.0.1:8670`. Set
`INTERFACES_API_URL=https://api.interfaces.teamofsilicons.com` in
production, and configure `HOST` and `PORT` for the server's listener. The
server fetches the API directly, so the browser does not need cross-origin
access. The service must return absolute asset URLs reachable by visitors.

## Things that surprise people

- `public/ui.cjs` and `public/ui.css` are built files. Edit `ui-src/` and build
  again; do not edit them by hand.
- Settings are read when the server starts, so restart it after changing one.
- The visitor's address is taken from `X-Forwarded-For` only when the request comes
  from a proxy on the same computer.

## More about the pages

The catalog cards, search field and button, platform badges, empty states and the
links that look like buttons are React components from the npm package
`@teamofsilicons/silicon-ui`, bundled into `public/ui.cjs` and `public/ui.css`.
They render on the server without hydration: search and links work with
native browser behavior, while Silicon UI's animations are not active on this
static catalog. The site sets its own colours and font for them at the top of
`public/site.css`. Where the package comes from and the licenses of everything in
the bundle are under `public/silicon-ui-licenses`.

To update the package, run `npm install --save-exact @teamofsilicons/silicon-ui@VERSION`
and `npm run build:ui`, bring `public/silicon-ui-licenses` up to date, look at the
pages, and commit the built files too.

Public listing URLs reject localhost names and literal private-network addresses by default
in both the registry and catalog. For an isolated local stack only, set
`INTERFACES_ALLOW_LOCAL_URLS=true` on both processes; `scripts/dev.py` does this
for its fixture stack. Sign-in callback and allowed-origin validation remains
separate and supports localhost for development without this setting.
This validation does not resolve external hostnames or inspect their redirects.

The app uses the locally hosted BDO Grotesk, Hedvig Letters Serif and Geist
Pixel fonts from Silicon Apps; their license files are in `public/fonts`.
