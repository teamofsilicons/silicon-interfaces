# Implementation and acceptance

## Delivery status

The Interfaces registry, catalog and Developer experience are live. See the [production activation record](production-2026-11-04.md) for exact releases, checks and remaining limits. Existing unrelated Apps deployment/runner edits were preserved. Package publication is separate.

The product contract remains [understanding.md](../understanding.md). Creation and management live in Silicon Developer; the separate Interfaces website is public discovery. See [local development](development.md) and [service operation](operations.md) for configuration and recovery.

## Implemented surfaces

- **Interfaces:** PostgreSQL registry, accepted co-creators/invitations, eligibility and review requests, secret lifecycle, durable retry/resume, listing drafts/publication, images, platform releases, private uploads and public search/detail/downloads. Public data excludes trust and authentication configuration.
- **Developer:** create/manage Interfaces; methods, ordering and copy; separately requested account details; custom ordered pages and review; signup/domain/remembered-browser rules; full branding and live preview; media, releases, creators, requests, history and Cell setup through the sealed BFF.
- **Accounts:** hosted multi-app consent, optional app scopes, S256 PKCE and confidential clients, app-audience credentials, refresh/revoke, organization checks, user access removal, trusted dynamic app access, verified custom contact sign-in, managed Google/Apple handoff, official Rust/browser SDK operations and separate Interface account-detail grants.
- **Apps:** required documentation for new publishing, named Markdown understandings, four license presets with actual terms, linked/uploaded licenses, public display/downloads and client/CLI support.
- **Cells:** a distinct broker with encrypted PKCE/upstream refresh state, exact origins/callbacks, browser binding, Cell-scoped capabilities, app tokens, rotating/idempotent renewal, revocation, trusted dynamic app selection, source JS/Rust helpers and Developer setup.

Existing Apps records retain null interface metadata until authors provide it. Their publishing eligibility is grandfathered, including when authors edit optional metadata. Existing documentation, understandings and licenses were not fabricated.

## Manual browser acceptance — 4 November 2026

These checks used the actual local services with synthetic accounts and local delivery/provider mocks. No production identity or production state was used. Protocol/unit evidence is separate below.

| Scenario | Observed result |
| --- | --- |
| Developer creation/settings | Created `potato-e2e`, saw its masked one-time secret, saved app IDs/explanations/redirects/origin/listing. Found and fixed legacy `dm` ID rejection. |
| Images/publication | Uploaded a PNG, selected logo/gallery, published and opened the public listing with creator, website and images; no trust label. |
| Release/download | Uploaded a harmless ZIP, created `0.1.0-qa`, enabled Windows and downloaded from the public page. Bytes matched SHA-256 `c752232554ae8684438f816e5fb292fd4a4ddbc227a6d1b193d18fa3f232aefb`. |
| Missing app detail | DM blocked sign-in until a verified phone existed. Recovery reached sign-in methods with the return destination. The synthetic phone was prepared using the local fixture/API workflow. |
| Deny/Continue | Deny returned `access_denied` without credentials. Continue issued separate app tokens; optional app details began unchecked. |
| Added apps | Existing session renewal returned only originally approved apps. Fresh consent preceded the two added app credentials. |
| Real target APIs | Interface-issued Apps and Interfaces tokens were accepted by the actual local APIs (HTTP 200). |
| Renewal/sign-out | Renewal succeeded; sign-out returned inactive introspection. |
| Account access removal | Accounts showed the Interface sessions/apps. Confirmed removal removed its entry; the open client could no longer renew; its retained Apps and Interfaces tokens both returned HTTP 401 at the actual services. Independent app access remained. |
| Standard Cell broker | Developer created/linked a Cell. Hosted consent returned to a frontend that consumed/removed the capability fragment. Session load, refresh and sign-out succeeded; settings saved afterward with the updated revision. |
| Trusted Cell broker | Signed in without app-list consent with zero initial apps, added Silicon Apps on demand, then signed out. |
| Verified custom UI/backend | Own email/code screen and app review completed through the confidential bridge; real Apps returned 200. Backend retained credentials and redirected to clean `/success`. Retested after recovery/cleanup changes through migration 0033. |
| Custom pages/scope separation | Saved required email and optional timezone on two named pages plus review. Existing Accounts login still visited those pages; selected timezone, reviewed Interface details, then separately approved apps. Interface account contained email/timezone; app scopes remained Briefcase `profile email`, DM `profile phone`, and Apps/Interfaces `profile`. Renewal preserved this separation. |
| Final sign-in transition | After the normal Accounts rebuild/migration through 0035, fresh sign-in reached the branded account chooser and configured first page without an error toast. Cancel showed “Nothing was shared.” |
| Redesigned creation | The Accounts blank-canvas style informed a three-step Basics, Apps and Review flow. At desktop and 390 px, a creator selected and previewed a real logo file, created a draft, saw the one-time secret, and replaced the logo without losing an unsaved description. A failed upload can be retried. |
| Catalog pagination | Desktop and 390 px browser checks with 35 synthetic listings verified Next and Previous retain the search; the phone page had no horizontal overflow. |
| App metadata | New-app Links step marked required docs. Saved URL, actual Markdown and attribution-unless-paid preset; reload persisted them. Uploaded a custom license; Continue prompted for unsaved changes, Stay preserved the draft, save/reload retained it. |
| Review request | Request showed `verified · pending`; it did not grant verification. |
| Responsive/branding | Actual 390 px Developer/catalog had no horizontal overflow. Consent rendered with its logo in light/dark at 390 and 1440 px. Custom flow editor and phone/dark preview rendered at 390 px. |
| Guides | Setup link reached the real use-case guide/anchor and example, alongside API/license/auth guides. |

Screenshots are retained locally under ignored `.dev/`: `catalog-desktop.png`, `catalog-mobile.png`, `developer-mobile.png`, `consent-{desktop,mobile}-{light,dark}.png`, `downstream-browser.png`, `cells-browser.png`, `trusted-browser.png`, `verified-browser.png`, `custom-flow-review.png`, `custom-flow-scopes.png` and `custom-flow-fresh-start.png`. They contain synthetic information, not tokens or interface secrets.

## Automated and protocol evidence

| Component | Checks |
| --- | --- |
| Interfaces workspace | 9 core tests and 3 explicitly enabled PostgreSQL recovery/concurrency tests passed; formatting check passed. |
| Real local registry API | `scripts/acceptance-api.py`: 20 checks passed, covering ownership, secret recovery, stale edits, credential-field rejection before pending writes, publication/privacy/downloads, creators and rotation. |
| Collaboration retries | `scripts/test-collaboration-replay.py`: concurrency, decision/leave replay, permissions and malformed-JSON rejection passed against local services. |
| Catalog | `npm run check`: 6 tests passed, including API failures, escaping, draft filtering, unsafe URL filtering and assets. |
| Developer | Typecheck/lint/build and 93 unit tests passed. Two focused mocked-API browser regressions cover unsaved navigation/history and complete flow/preview configuration shape. |
| Apps | Agent reported 73 server and 10 CLI tests passed, plus store typecheck/lint. Two focused metadata handler tests passed, including legacy null/grandfathering and new publishing gate. |
| Cells | Workspace tests passed with marked infrastructure tests ignored; 5 interface server tests, separate PostgreSQL broker test, client build and 23 JS tests passed. Real-service drivers passed downstream Apps, trusted dynamic access, stale/revoked replay, confidential rejection without a Cell, and origin/browser/cross-Cell isolation. |
| Accounts | Final focused Interface authentication 20/20, CORS integration 1/1, Apps integration 4/4 and Rust client 57 checks passed. The full authentication suite passed earlier; its complete run count was not retained. Web typecheck, lint, production build and SDK build passed. Coverage includes hosted/verified/trusted sign-in, PKCE/client/proof binding, provider mocks, work accounts, policy/scope isolation and interrupted bridge recovery. |

An API test attempt ran during the local Accounts restart and failed with connection refused. After readiness, all 20 checks passed. This was a test ordering issue, not a product failure.

An Accounts test invocation initially used the wrong default PostgreSQL port; rerunning against the dedicated test database passed. The normal final local rebuild applied migrations through 0035 and exited successfully. All 20 real registry API checks passed again against that final running stack. Accounts, Apps and Cells whitespace checks passed.

## Boundaries

- Google/Apple use managed credentials and hosted provider handoff. BYO provider credential storage/management for Interfaces is not implemented; those secret fields are rejected before registry persistence.
- Cells uses public S256 PKCE. Confidential-only Interfaces use their own backend; setup rejects an unsupported connection before creating a Cell.
- Published Cells 0.1.0 does not include the new `InterfaceAuth` helper. Source and the documented HTTP contract include it; package publication remains separate.
- Interface Cell sign-in is disabled by default in the production Developer portal until the populated Cells control database can be upgraded with an erasure-aware backup and verified recovery path. Existing Cells features are unaffected.
- URL checks reject localhost names and literal private-network IPs; they do not resolve arbitrary external DNS or inspect redirect destinations.
- Real production OAuth provider sign-in and package publication have not been exercised by the local acceptance checks above. Production infrastructure, DNS/TLS and migrations were verified as recorded in the activation record.

Package publication, real external-provider acceptance and the disabled production Cell integration remain separate from the local evidence above.

## Organization publishers

Create accepts `organization_id`. `GET /v1/organizations` returns current context; `GET /v1/people` returns invitation counts. An organization creator gets Read/Edit, with no secret returned on creation. Publish/release requires Publish; credentials, collaborators, verification requests, Cell links and organization access require Manage. `PUT /v1/interfaces/{id}/organization-access` accepts `{revision, access}`. `visibility` is public or private; private published listings and uploads use the organization resource audience. Anonymous catalog results remain public-only. Authenticated catalog results include authorized private publications. Organization ownership survives creator departure, and operation replays recheck current grants. The generic Rust client/CLI request method exposes these routes. See the Apps organization-publishing guide for the shared policy JSON.


### Organization authors and interface lifecycle

A work account defaults to its organization when creating an interface. Create permission is required. An explicit `organization_id: null` chooses a personal publisher.

In **Creators → Organization authors**, enter an organization ID. The invitation API accepts `{"target":"org:studio"}` on `POST /v1/interfaces/{id}/invites`. A recipient with Interfaces Manage permission can respond in **Invitations**. Accepted members use their organization's Interfaces Read, Edit and Publish grants. A host manager can remove an organization in **Creators** or with `DELETE /v1/interfaces/{id}/organization-authors/{org}` and the current revision.

In **Settings**, a manager can type the interface ID and choose **Delete interface**. The API accepts `DELETE /v1/interfaces/{id}` with the exact `interface_id` and `revision`. Deletion hides the listing and uploads, cancels pending invitations and disables Accounts sign-in. **Interfaces → Deleted interfaces → Restore interface** restores the prior publication state within 30 days. Use `GET /v1/interfaces?mine=true&deleted=true` for the recovery revision and deadline, then `POST /v1/interfaces/{id}/restore` with that revision. The ID stays reserved.
