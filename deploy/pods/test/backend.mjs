// Every address of the server over HTTP: the normal case, without sign-in, with somebody else's
// sign-in and with wrong input; then move-data. See ../README.md.
import fs from "node:fs";
import { answers, asked, call, check, control, finish, host, makeBucket, newKey, part, pathOf, png, random, ready, seen, sha256, sleep, sql, stored, token, until, upload, withFaults } from "./tools.mjs";

// ---- the list of routes, read from the source --------------------------------------------------
const source = fs.readdirSync("/source").filter((f) => f.endsWith(".rs") && !/tests?\.rs$/.test(f)).map((f) => fs.readFileSync(`/source/${f}`, "utf8")).join("\n");
const routes = source.split(/\.route\(/).slice(1).flatMap((text) => {
  let depth = 1, end = 0;
  while (depth && end < text.length) depth += { "(": 1, ")": -1 }[text[end++]] ?? 0;
  const [path] = text.match(/"\/[^"]*"/) ?? ['"?"'];
  return [...text.slice(0, end).matchAll(/\b(get|post|put|patch|delete)\(/g)].map((m) => ({ method: m[1].toUpperCase(), path: path.slice(1, -1) }));
});
const pattern = (path) => new RegExp(`^${path.replace(/\{[^}]*\}/g, "[^/]+")}$`);

// ---- shortcuts ---------------------------------------------------------------------------------
const make = (id, more = {}) => call("POST", "/v1/interfaces", { as: "mira", ...more, body: { interface_id: id, name: `Interface ${id}`, app_ids: ["briefcase", "dm"], ...more.body } });
const to = (method, id, rest = "") => (as, body, more) => call(method, `/v1/interfaces/${id}${rest}`, { as, body, ...more });
const show = async (id, as = "mira") => (await call("GET", `/v1/interfaces/${id}`, { as })).body.interface;
const revision = async (id, as) => (await show(id, as))?.revision;
/** A change with the current revision, by its owner. */
const change = async (method, id, rest, body = {}, as = "mira", more) => call(method, `/v1/interfaces/${id}${rest}`, { as, body: { revision: await revision(id, as), ...body }, ...more });
const invite = async (id, target, as = "mira") => (await call("POST", `/v1/interfaces/${id}/invites`, { as, body: { target } })).body.invite?.id;
const listing = { description: "A made-up tool", logo_url: "https://pictures.example.com/logo.png", platforms: ["web"], website_url: "https://tool.example.com" };
const published = async (id) => { await make(id); await change("PATCH", id, "", listing); return change("POST", id, "/publish"); };
const ids = (answer) => answer.body.interfaces?.map((i) => i.interface_id);

await part("Starting", async () => {
  await makeBucket();
  check("migrate", (await host("server migrate")).code, 0);
  for (const wrong of ["server move-data", "server move-data --from /nowhere", "server unknown-command"]) check(`"${wrong.slice(7)}" ends with an error`, (await host(wrong)).code !== 0);
  await Promise.all([host("start 1"), host("start 2")]);
  await Promise.all([ready(0), ready(1)]);
  check(`the source has ${routes.length} routes, and this test can read them all`, routes.length > 25 && !routes.some((r) => r.path === "?") && !/\.(nest|route_service|fallback|nest_service)\(/.test(source));
});

await part("The encrypted connection to the database", async () => {
  await call("GET", "/health/ready");
  const connections = (await sql("SELECT ssl, count(*) FROM pg_stat_ssl JOIN pg_stat_activity USING(pid) WHERE backend_type='client backend' AND application_name<>'tests' GROUP BY 1")).map(([ssl]) => ssl);
  check("migrate and serve work with two authorities of which the second is the right one, and every connection is encrypted", connections, ["t"]);
  const never = async (what, address) => {
    await host("remove 2");
    await host(`start 2 -e 'INTERFACES_DATABASE_URL=postgres://postgres@${address}'`);
    await until("the server", async () => (await call("GET", "/healthz", { copy: 1 })).status === 200, 30);
    const statuses = new Set();
    for (let i = 0; i < 10; i++) { statuses.add((await call("GET", "/readyz", { copy: 1 })).status); await sleep(1000); }
    check(`${what}: the server never becomes ready`, [...statuses], [503]);
  };
  await never("only the wrong authority", "postgres:5432/interfaces?sslmode=verify-full&sslrootcert=/certificates/wrong.pem");
  await never("a certificate for another name", "another-name:5432/interfaces?sslmode=verify-full&sslrootcert=/certificates/rds.pem");
  await host("remove 2");
  await host("start 2");
  await ready(1);
});

await part("Health", async () => {
  for (const path of ["/health", "/healthz", "/readyz", "/health/ready"]) answers(`GET ${path}`, await call("GET", path), 200);
  await withFaults([{ path: ".", mode: "down" }], async () => {
    answers("Accounts and Organizations are down: /readyz stays good", await call("GET", "/readyz"), 200);
    answers("... and so does the public catalog", await call("GET", "/v1/interfaces"), 200);
  });
  await host("freeze postgres");
  await sleep(1500); // the server remembers the last answer for a second
  const start = Date.now();
  const [live, isReady] = await Promise.all([call("GET", "/healthz"), call("GET", "/readyz")]);
  const seconds = Math.round((Date.now() - start) / 1000);
  await host("thaw postgres");
  answers("the database does not answer: /healthz stays good", live, 200);
  answers("... and /readyz says no", isReady, 503);
  check(`... within 5 seconds, not after ${seconds}`, seconds <= 5);
  await ready(0);
  answers("... and it is good again when the database is back", await call("GET", "/health/ready"), 200);
});

await part("Who is signed in", async () => {
  for (const aud of ["silicon-interfaces", "developer"]) {
    const me = await call("GET", "/v1/me", { as: { token: await token("mira", "good", aud) } });
    check(`a session of ${aud}`, [me.status, me.body.account?.id, me.body.eligibility, me.body.invites], [200, "c:mira", { verified: false, trusted: false }, []]);
  }
  for (const kind of ["expired", "wrong-app", "two-apps", "other-issuer", "id-token", "forged", "unsigned"]) answers(`a token that is ${kind}`, await call("GET", "/v1/me", { as: { token: await token("mira", kind) } }), 401);
  answers("a good token of somebody who signed out", await call("GET", "/v1/me", { as: "gone" }), 401);
  for (const odd of ["", "x", "a.b.c", "é", "x".repeat(6000)]) answers(`"${odd.slice(0, 9)}" instead of a token`, await call("GET", "/v1/me", { headers: { authorization: Buffer.from(`Bearer ${odd}`).toString("latin1") } }), 401);
  const orgs = await call("GET", "/v1/organizations", { as: "lena" });
  check("GET /v1/organizations", [orgs.status, orgs.body.organizations?.map((o) => [o.org_id, o.admin])], [200, [["northwind", true]]]);
  check("... of somebody without one", (await call("GET", "/v1/organizations", { as: "helper" })).body.organizations, []);
});

await part("Creating", async () => {
  const key = newKey();
  const made = await make("first", { key });
  answers("a new interface", made, 200);
  check("... with a secret and its creator", [/^sif_secret_/.test(made.body.interface_secret), made.body.interface.creators.map((c) => c.id), made.body.interface.revision, made.body.interface.published], [true, ["c:mira"], 1, false]);
  check("the same request with the same key gives the same answer", (await make("first", { key })).body, made.body);
  answers("the same key for something else", await make("second", { key }), 409, "conflict");
  answers("somebody else's key does not open it", await make("first", { key, as: "yuki" }), 409);
  answers("a name that is taken", await make("first", { as: "yuki" }), 409, "conflict");
  answers("no Idempotency-Key", await make("no-key", { key: null }), 422, "invalid_input");
  answers("an Idempotency-Key of 201 characters", await make("long-key", { key: "k".repeat(201) }), 422, "invalid_input");
  const wrong = { "a bad ID": { interface_id: "No Spaces" }, "an ID that is too short": { interface_id: "ab" }, "no name": { name: " " }, "a name of 161 characters": { name: "n".repeat(161) }, "no app": { app_ids: [] }, "the same app twice": { app_ids: ["dm", "dm"] }, "an unknown kind": { kind: "royal" }, "a field that isn't for creating": { published: true }, "somebody else as creator": { created_by: "x" }, "a logo without https": { logo_url: "http://pictures.example.com/a.png" }, "a logo on a private address": { logo_url: "https://10.0.0.1/a.png" }, "a number as a name": { name: 5 } };
  for (const [what, body] of Object.entries(wrong)) answers(what, await make("wrong", { body }), 422);
  answers("a kind this person may not have", await make("wrong", { body: { kind: "trusted" } }), 403, "interface_tier_not_allowed");
  check("none of these left something behind", await sql("SELECT count(*) FROM interfaces WHERE interface_id='wrong'"), [["0"]]);
  check("somebody verified may", (await make("verified", { as: "vera", body: { kind: "verified" } })).body.interface?.kind, "verified");
  for (const [what, raw] of [["broken JSON", "{"], ["a list instead of an object", "[]"], ["nothing", ""]]) {
    const answer = await call("POST", "/v1/interfaces", { as: "mira", raw: Buffer.from(raw), headers: { "content-type": "application/json" } });
    check(`${what} is refused (${answer.status})`, [400, 422].includes(answer.status));
  }
  answers("a text instead of JSON", await call("POST", "/v1/interfaces", { as: "mira", raw: Buffer.from("hello"), headers: { "content-type": "text/plain" } }), 415);
  // The server counts what arrives, not what is announced. It says no after the first megabyte.
  answers("2 MB of JSON", await call("POST", "/v1/interfaces", { as: "mira", raw: (async function* () { yield Buffer.alloc(1_200_000, " "); await sleep(20_000); })(), headers: { "content-type": "application/json", "content-length": 2_000_000 } }), 413);
  check("an address that doesn't exist, and a method that doesn't", [(await call("GET", "/v1/nothing")).status, (await call("PUT", "/v1/me")).status], [404, 405]);
  check("GET /v1/interfaces/availability: taken, free, bad", (await Promise.all(["first", "still-free", "NO"].map((id) => call("GET", `/v1/interfaces/availability/${id}`)))).map((a) => a.body.available), [false, true, false]);
});

await part("Reading", async () => {
  check("the owner sees everything", (({ permissions, app_ids, pending_operation }) => ({ permissions, app_ids, pending_operation }))(await show("first")), { permissions: { read: true, edit: true, publish: true, manage: true }, app_ids: ["briefcase", "dm"], pending_operation: null });
  for (const [who, as] of [["a stranger", "yuki"], ["somebody who isn't signed in", undefined]]) answers(`${who} can't even see that a draft exists`, await call("GET", "/v1/interfaces/first", { as }), 404, "not_found");
  check("... the answer is the same as for one that doesn't exist", (await call("GET", "/v1/interfaces/first", { as: "yuki" })).body, (await call("GET", "/v1/interfaces/never-made", { as: "yuki" })).body);
  check("one's own list", ids(await call("GET", "/v1/interfaces?mine=true", { as: "mira" })), ["first"]);
  check("... is empty for a stranger", ids(await call("GET", "/v1/interfaces?mine=true", { as: "yuki" })), []);
  answers("... and needs a sign-in", await call("GET", "/v1/interfaces?mine=true"), 401);
  check("a draft isn't in the catalog", [ids(await call("GET", "/v1/interfaces?q=first")), ids(await call("GET", "/v1/interfaces?q=first", { as: "yuki" }))], [[], []]);
  for (const q of ["limit=0", "limit=101", "limit=x", "offset=-1"]) answers(`the catalog with ${q}`, await call("GET", `/v1/interfaces?${q}`), 422);
});

await part("Changing", async () => {
  const patch = to("PATCH", "first");
  const key = newKey();
  const body = { revision: 1, name: "Räder & Söhne 🤖", description: "%_ '; DROP TABLE interfaces; --" };
  const saved = await patch("mira", body, { key });
  check("a change", [saved.status, saved.body.interface?.name, saved.body.interface?.revision, "interface_secret" in saved.body], [200, body.name, 2, false]);
  check("the same with the same key", (await patch("mira", body, { key })).body, saved.body);
  answers("the same key for another change", await patch("mira", { ...body, name: "x" }, { key }), 409, "conflict");
  answers("an old revision", await patch("mira", { revision: 1, name: "Old" }), 409, "conflict");
  answers("no revision", await patch("mira", { name: "None" }), 409, "conflict");
  answers("a stranger", await patch("yuki", { revision: 2, name: "Stolen" }), 403, "not_a_creator");
  const two = await Promise.all(["One", "Two"].map((name, copy) => patch("mira", { revision: 2, name }, { copy })));
  check("two changes of the same revision at once: one wins", two.map((a) => a.status).sort(), [200, 409]);
  const wrong = { "a field that can't be changed": { published: true }, "an unknown field": { nonsense: 1 }, "an unknown visibility": { visibility: "secret" }, "a redirect with a fragment": { redirect_uris: ["https://a.example.com/#x"] }, "a redirect without https": { redirect_uris: ["http://a.example.com/"] }, "an origin with a path": { allowed_origins: ["https://a.example.com/x"] }, "an unknown platform": { platforms: ["toaster"] }, "21 pictures": { images: Array(21).fill("https://a.example.com/x.png") }, "a link without a label": { links: [{ label: "", url: "https://a.example.com" }] }, "a password in the design": { branding: { password: "made-up" } }, "a client secret in the sign-in": { signin_config: { google: { client_secret: "made-up" } } }, "a description of an app that isn't chosen": { app_descriptions: { ring: "why" } }, "javascript as a website": { website_url: "javascript:alert(1)" } };
  for (const [what, fields] of Object.entries(wrong)) answers(what, await patch("mira", { revision: 3, ...fields }), 422);
  const now = await show("first");
  check("none of these changed it or left it waiting", [now.revision, now.pending_operation], [3, null]);
  const full = { ...listing, redirect_uris: ["https://tool.example.com/back", "http://localhost:3000/back"], allowed_origins: ["https://tool.example.com"], links: [{ label: "Help", url: "https://tool.example.com/help" }], app_descriptions: { dm: "To write to you" }, branding: { light: { accent: "#112233" } }, signin_config: { public_client: true, methods: { email: true } } };
  const all = await patch("mira", { revision: 3, ...full });
  check("every setting at once is saved as it was sent", Object.fromEntries(Object.keys(full).map((k) => [k, all.body.interface?.[k]])), full);
});

await part("The secret", async () => {
  const [path, key] = ["/v1/interfaces/first/rotate-secret", newKey()];
  const body = { revision: await revision("first") };
  const turned = await call("POST", path, { as: "mira", body, key });
  check("a new one", [turned.status, /^sif_secret_/.test(turned.body.interface_secret)], [200, true]);
  check("the same key gives the same secret again, also after Accounts forgot it", (await until("the acknowledgement", async () => (await sql("SELECT count(*) FROM operations WHERE NOT accounts_acknowledged"))[0][0] === "0", 30), (await call("POST", path, { as: "mira", body, key })).body), turned.body);
  answers("an old revision", await call("POST", path, { as: "mira", body }), 409);
  answers("a stranger", await call("POST", path, { as: "yuki", body }), 403);
  answers("a stranger with the owner's key", await call("POST", path, { as: "yuki", body, key }), 403);
  const everywhere = await Promise.all(["", "/history", "/requests", "/readiness", "/uploads", "/invites"].map((rest) => call("GET", `/v1/interfaces/first${rest}`, { as: "mira" })));
  check("nothing else ever shows it", JSON.stringify([...everywhere.map((a) => a.body), (await call("GET", "/v1/interfaces?mine=true", { as: "mira" })).body]).includes("sif_secret_"), false);
  check("... and the database doesn't hold it readably", await sql("SELECT count(*) FROM operations WHERE operations::text LIKE '%sif_secret_%'"), [["0"]]);
});

await part("Publishing", async () => {
  await make("shop");
  const ready = await call("GET", "/v1/interfaces/shop/readiness", { as: "mira" });
  check("what is missing", [ready.status, ready.body.ready, ready.body.missing?.length], [200, false, 3]);
  answers("too early", await change("POST", "shop", "/publish"), 422);
  await change("PATCH", "shop", "", listing);
  check("nothing is missing", (await call("GET", "/v1/interfaces/shop/readiness", { as: "mira" })).body, { ready: true, missing: [] });
  answers("a stranger can't publish it", await call("POST", "/v1/interfaces/shop/publish", { as: "yuki", body: { revision: 2 } }), 403);
  const key = newKey();
  const body = { revision: 2 };
  const done = await call("POST", "/v1/interfaces/shop/publish", { as: "mira", body, key });
  check("published", [done.status, done.body.interface?.published], [200, true]);
  check("the same with the same key", (await call("POST", "/v1/interfaces/shop/publish", { as: "mira", body, key })).body, done.body);
  const seenBy = await call("GET", "/v1/interfaces/shop");
  check("everybody sees it, but not its settings", [seenBy.status, seenBy.body.interface?.name, ["app_ids", "kind", "redirect_uris", "allowed_origins", "signin_config", "revision"].filter((k) => k in (seenBy.body.interface ?? {}))], [200, "Interface shop", []]);
  check("the catalog has it, also for people who are signed in", [ids(await call("GET", "/v1/interfaces?q=SHOP")), ids(await call("GET", "/v1/interfaces?q=shop", { as: "yuki" }))], [["shop"], ["shop"]]);
  check("% and _ in a search are plain letters", ids(await call("GET", "/v1/interfaces?q=%25")), []);
  await published("shop-two");
  const page = await call("GET", "/v1/interfaces?limit=1&offset=1");
  check("the second page", [ids(page), page.body.pagination], [["shop"], { limit: 1, offset: 1, has_more: false }]);
  answers("taking away what a published one needs", await change("PATCH", "shop", "", { description: "" }), 422);
  answers("private: nobody else sees it", await change("PATCH", "shop", "", { visibility: "private" }), 200);
  check("... neither a visitor nor a stranger", [(await call("GET", "/v1/interfaces/shop")).status, (await call("GET", "/v1/interfaces/shop", { as: "yuki" })).status, ids(await call("GET", "/v1/interfaces?q=shop", { as: "yuki" }))], [404, 404, ["shop-two"]]);
  await change("PATCH", "shop", "", { visibility: "public" });
  answers("a stranger can't hide it", await call("POST", "/v1/interfaces/shop/unpublish", { as: "yuki", body: { revision: 5 } }), 403);
  answers("an old revision", await call("POST", "/v1/interfaces/shop/unpublish", { as: "mira", body: { revision: 1 } }), 409);
  answers("hidden", await change("POST", "shop", "/unpublish"), 200);
  answers("... and gone for visitors", await call("GET", "/v1/interfaces/shop"), 404);
});

await part("Inviting", async () => {
  await make("team");
  const path = "/v1/interfaces/team/invites";
  const send = (target, more) => call("POST", path, { as: "mira", body: { target }, ...more });
  const key = newKey();
  const pair = await Promise.all([0, 1].map((copy) => send("c:tomas", { key, copy })));
  check("an invitation, sent twice at once with the same key, is one", [pair.map((a) => a.status), pair[0].body], [[200, 200], pair[1].body]);
  const id = pair[0].body.invite.id;
  answers("... and with another key it is pending already", await send("c:tomas"), 409);
  answers("the same key for somebody else", await send("si:helper", { key }), 409);
  answers("oneself", await send("c:mira"), 409);
  answers("nobody has this ID", await send("c:nobody"), 404, "account_not_found");
  answers("no such organization", await send("org:nowhere"), 422);
  for (const wrong of ["tomas", "", 7]) answers(`"${wrong}" isn't an ID`, await send(wrong), 422);
  answers("a stranger can't invite", await send("si:helper", { as: "yuki" }), 403);
  answers("a stranger can't see who is invited", await call("GET", path, { as: "yuki" }), 403);
  check("the list", (await call("GET", path, { as: "mira" })).body.invites?.map((i) => [i.id, i.target.id, i.status]), [[id, "c:tomas", "pending"]]);
  check("the invited person sees it", (await call("GET", "/v1/me", { as: "tomas" })).body.invites?.map((i) => [i.id, i.interface_name]), [[id, "Interface team"]]);
  answers("... but not the draft yet", await call("GET", "/v1/interfaces/team", { as: "tomas" }), 404);
  for (const answer of ["accept", "decline"]) {
    answers(`somebody else can't ${answer} it`, await call("POST", `/v1/invites/${id}/${answer}`, { as: "yuki", body: {} }), 403);
    answers(`... nor without a sign-in`, await call("POST", `/v1/invites/${id}/${answer}`, { body: {} }), 401);
    for (const bad of ["00000000-0000-4000-8000-999999999999", "x"]) answers(`${answer} an invitation that doesn't exist`, await call("POST", `/v1/invites/${bad}/${answer}`, { as: "tomas", body: {} }), 404);
  }
  const no = newKey();
  const decline = () => call("POST", `/v1/invites/${id}/decline`, { as: "tomas", body: {}, key: no });
  check("declining", (await decline()).body, { declined: true });
  check("the old invitation's key doesn't invite again", [(await send("c:tomas", { key })).body, (await call("GET", "/v1/me", { as: "tomas" })).body.invites], [pair[0].body, []]);
  answers("a declined one can't be accepted", await call("POST", `/v1/invites/${id}/accept`, { as: "tomas", body: {} }), 409);
  const second = await invite("team", "c:tomas");
  const yes = newKey();
  const accept = () => call("POST", `/v1/invites/${second}/accept`, { as: "tomas", body: {}, key: yes });
  check("invited again and accepted", (await accept()).body, { accepted: true });
  check("the old decline, repeated, changes nothing", [(await decline()).status, (await show("team")).creators.length], [404, 2]);
  answers("the new creator can change it", await change("PATCH", "team", "", { name: "Ours" }, "tomas"), 200);
  check("people one invited, most used first", (await call("GET", "/v1/people", { as: "mira" })).body.items?.map((p) => [p.id, p.sent, p.received]), [["c:tomas", 2, 0]]);
  answers("leaving with an old revision", await call("POST", "/v1/interfaces/team/leave", { as: "tomas", body: { revision: 1 } }), 409);
  answers("a stranger can't leave", await call("POST", "/v1/interfaces/team/leave", { as: "yuki", body: { revision: 1 } }), 403);
  const [bye, leave] = [newKey(), { revision: await revision("team") }];
  check("leaving, twice with the same key", (await Promise.all([1, 2].map(() => call("POST", "/v1/interfaces/team/leave", { as: "tomas", body: leave, key: bye })))).map((a) => a.body), Array(2).fill({ left: true }));
  check("the old acceptance, repeated, doesn't bring them back", [(await accept()).status, (await show("team")).creators.length], [200, 1]);
  answers("who left can't change it", await call("PATCH", "/v1/interfaces/team", { as: "tomas", body: { revision: 5, name: "x" } }), 403);
  answers("the last creator can't leave", await change("POST", "team", "/leave"), 409);
});

await part("Files", async () => {
  await published("files");
  const picture = await png();
  const send = (bytes, more) => upload("files", bytes, { as: "mira", ...more });
  const image = await send(picture, { name: "logo.png", type: "image/png", category: "image" });
  check("a picture", [image.status, (({ filename, content_type, size, sha256: sum, category }) => [filename, content_type, size, sum, category])(image.body.upload ?? {})], [200, ["logo.png", "image/png", picture.length, sha256(picture), "image"]]);
  check("its address is the server's public one", image.body.upload?.url.startsWith("https://interfaces.example.com/v1/interfaces/files/uploads/"));
  const [program, key, oddName] = [random(1_000_001), newKey(), "Größe 100% + ünï 🤖.zip"];
  const file = await send(program, { name: oddName, key });
  check("a file with an odd name", [file.status, file.body.upload?.filename], [200, oddName]);
  check("the same with the same key", (await send(program, { name: oddName, key })).body, file.body);
  answers("the same key for another file", await send(random(5), { name: oddName, key }), 409);
  answers("the same key with another name", await send(program, { name: "other.zip", key }), 409);
  answers("a file whose size isn't known before", await send((async function* () { yield random(100); yield random(100); })(), { name: "stream.bin" }), 200);
  const twins = newKey();
  const same = await Promise.all([0, 1].map((copy) => send(program, { name: "twins.bin", key: twins, copy })));
  check("the same file twice at once is one", [same.map((a) => a.status), same[0].body], [[200, 200], same[1].body]);
  const wrong = [["an empty file", random(0), {}, 422], ["a text that says it is a picture", Buffer.from("hello"), { type: "image/png", category: "image" }, 422], ["a PNG that says it is a JPEG", picture, { type: "image/jpeg", category: "image" }, 422], ["a picture of an unknown type", picture, { type: "image/svg+xml", category: "image" }, 422], ["a picture 9000 pixels wide", await png(9000, 1), { type: "image/png", category: "image" }, 422], ["an unknown category", picture, { category: "secret" }, 422], ["no name", picture, { name: "" }, 422], ["a name with a folder", picture, { name: "../x" }, 422], ["a name with a quote", picture, { name: 'a"b' }, 422], ["a name with a line break", picture, { name: "a\r\nb" }, 422], ["a name of 181 characters", picture, { name: "n".repeat(181) }, 422], ["no Idempotency-Key", picture, { key: null }, 422]];
  for (const [what, bytes, more, status] of wrong) answers(what, await send(bytes, more), status);
  const tooLarge = (size, more) => send((async function* () { yield Buffer.alloc(10); await sleep(20_000); })(), { headers: { "content-length": size }, ...more });
  answers("a picture that says it has more than 10 MB", await tooLarge(10 * 1024 * 1024 + 1, { type: "image/png", category: "image" }), 413, "upload_too_large");
  answers("a file that says it has more than 512 MB", await tooLarge(512 * 1024 * 1024 + 1), 413, "upload_too_large");
  answers("a picture that turns out to have more than 10 MB", await send((async function* () { for (let i = 0; i < 11; i++) yield Buffer.alloc(1024 * 1024); })(), { type: "image/png", category: "image" }), 413, "upload_too_large");
  answers("a stranger can't upload", await send(picture, { as: "yuki" }), 403);
  answers("... nor somebody without a sign-in", await send(picture, { as: undefined }), 401);
  answers("... nor to an interface that doesn't exist", await upload("never-made", picture, { as: "mira" }), 404);

  const [logo, zip] = [pathOf(image.body.upload.url), pathOf(file.body.upload.url)];
  const list = "/v1/interfaces/files/uploads";
  check("the list of files", (await call("GET", list, { as: "mira" })).body.uploads?.length, 4);
  answers("... is not for strangers", await call("GET", list, { as: "yuki" }), 403);
  const got = await call("GET", zip, { as: "mira" });
  check("the owner gets the file back byte for byte", got.bytes.equals(program));
  check("... as a download that a browser doesn't open", ["content-type", "content-length", "x-content-type-options", "content-security-policy"].map((h) => got.headers[h]), ["application/octet-stream", String(program.length), "nosniff", "default-src 'none'; sandbox"]);
  const [, savedAs] = got.headers["content-disposition"]?.match(/^attachment; filename\*=UTF-8''(.*)$/) ?? [];
  check("... and the browser saves it under its own name", decodeURIComponent(savedAs ?? ""), oddName);
  check("a file no listing uses: nothing for a stranger or a visitor", [(await call("GET", zip, { as: "yuki" })).status, (await call("GET", zip)).status], [404, 401]);
  for (const bad of ["x", "00000000-0000-4000-8000-999999999999"]) answers(`the file "${bad}"`, await call("GET", `${list}/${bad}`, { as: "mira" }), 404);
  answers("a file at another interface's address", await call("GET", logo.replace("/files/", "/first/"), { as: "mira" }), 404);
  answers("used as the logo", await change("PATCH", "files", "", { logo_url: image.body.upload.url }), 200);
  const open = await call("GET", logo);
  check("... now everybody gets it, as a picture", [open.status, open.headers["content-type"], open.bytes.equals(picture)], [200, "image/png", true]);

  // Releases are made of files.
  const release = (body, as) => change("POST", "files", "/releases", { version: "1.0.0", notes: "First", assets: [{ platform: "macos", upload_id: file.body.upload.id }], ...body }, as);
  const badOnes = { "a bad version": { version: "1 0" }, "no files": { assets: [] }, "a release for the web": { assets: [{ platform: "web", upload_id: file.body.upload.id }] }, "a file that isn't there": { assets: [{ platform: "macos", upload_id: "00000000-0000-4000-8000-999999999999" }] }, "a picture as a program": { assets: [{ platform: "macos", upload_id: image.body.upload.id }] }, "notes that are too long": { notes: "n".repeat(20_001) } };
  for (const [what, body] of Object.entries(badOnes)) answers(what, await release(body), 422);
  answers("a stranger can't release", await call("POST", "/v1/interfaces/files/releases", { as: "yuki", body: { revision: 4, version: "9", assets: [] } }), 403);
  const out = await release();
  check("a release", [out.status, out.body.interface?.releases.map((r) => [r.version, r.assets[0].filename, r.assets[0].sha256])], [200, [["1.0.0", oddName, sha256(program)]]]);
  answers("the same version again", await release(), 409);
  check("now everybody can download it", sha256((await call("GET", zip)).bytes), sha256(program));
  await change("POST", "files", "/unpublish");
  answers("... and after hiding it nobody", await call("GET", zip), 401);

  await sql("INSERT INTO upload_reservations(id,upload_id,active,reserved_bytes,expires_at) VALUES(gen_random_uuid(),gen_random_uuid(),false,1073741824,now()+interval '1 hour')");
  answers("the storage is full", await send(random(10)), 507, "upload_capacity");
  await sql("DELETE FROM upload_reservations WHERE reserved_bytes=1073741824");
  await sql("INSERT INTO upload_reservations(id,upload_id,reserved_bytes,expires_at) SELECT gen_random_uuid(),gen_random_uuid(),7,now()+interval '1 hour' FROM generate_series(1,4)");
  answers("four uploads are running already", await send(random(10)), 429, "upload_busy");
  await sql("DELETE FROM upload_reservations WHERE reserved_bytes=7");
  await host("freeze s3");
  const stopped = send(random(10), { name: "slow-storage.bin" });
  await sleep(4000);
  answers("the file storage hangs: /readyz stays good", await call("GET", "/readyz"), 200);
  await host("thaw s3");
  answers("... and the upload goes on when it is back", await stopped, 200);
});

await part("Deleting and restoring", async () => {
  await published("old");
  const pending = await invite("old", "si:helper");
  const remove = (body, as = "mira", more) => call("DELETE", "/v1/interfaces/old", { as, body, ...more });
  answers("without typing its ID", await remove({ revision: 3 }), 422);
  answers("a stranger", await remove({ revision: 3, interface_id: "old" }, "yuki"), 403);
  answers("an old revision", await remove({ revision: 1, interface_id: "old" }), 409);
  const key = newKey();
  const gone = await remove({ revision: 3, interface_id: "old" }, "mira", { key });
  answers("deleted", gone, 200);
  check("the same with the same key", (await remove({ revision: 3, interface_id: "old" }, "mira", { key })).body, gone.body);
  check("nobody sees it any more, not even its owner", [(await call("GET", "/v1/interfaces/old")).status, (await call("GET", "/v1/interfaces/old", { as: "mira" })).status, ids(await call("GET", "/v1/interfaces?q=old"))], [404, 404, []]);
  check("... but the list of deleted ones has it", (await call("GET", "/v1/interfaces?mine=true&deleted=true", { as: "mira" })).body.interfaces?.map((i) => [i.interface_id, i.restore_until - i.deleted_at]), [["old", 30 * 86400]]);
  check("... only for its owner", ids(await call("GET", "/v1/interfaces?mine=true&deleted=true", { as: "yuki" })), []);
  check("its open invitation is over", [(await call("GET", "/v1/me", { as: "helper" })).body.invites, (await call("POST", `/v1/invites/${pending}/accept`, { as: "helper", body: {} })).status], [[], 404]);
  answers("its ID stays taken", await make("old", { as: "yuki" }), 409);
  answers("it can't be changed", await call("PATCH", "/v1/interfaces/old", { as: "mira", body: { revision: 4, name: "x" } }), 403);
  const restore = (as, more) => call("POST", "/v1/interfaces/old/restore", { as, body: { revision: 4 }, ...more });
  answers("a stranger can't restore it", await restore("yuki"), 403);
  await sql("UPDATE interfaces SET state=jsonb_set(state,'{deleted_at}',to_jsonb((state->>'deleted_at')::bigint-31*86400)) WHERE interface_id='old'");
  answers("after 31 days it is too late", await restore("mira"), 409);
  await sql("UPDATE interfaces SET state=jsonb_set(state,'{deleted_at}',to_jsonb((state->>'deleted_at')::bigint+31*86400)) WHERE interface_id='old'");
  answers("restored", await restore("mira"), 200);
  answers("... twice doesn't work", await call("POST", "/v1/interfaces/old/restore", { as: "mira", body: { revision: 5 } }), 409);
  answers("everybody sees it again", await call("GET", "/v1/interfaces/old"), 200);
  const history = (await call("GET", "/v1/interfaces/old/history", { as: "mira" })).body.events?.map((e) => e.action);
  check("the history tells it all, newest first", history, ["restore", "delete", "creator_invited", "publish", "update", "create"]);
  answers("... but not to a stranger", await call("GET", "/v1/interfaces/old/history", { as: "yuki" }), 403);
});

await part("Interfaces of an organization", async () => {
  const lena = (method, rest, body, more) => change(method, "work", rest, body, "lena", more);
  const made = await make("work", { as: "omar", body: { app_ids: ["dm"] } });
  check("a member creates one: private, for the organization, and without showing the secret", [made.status, made.body.interface?.organization_id, made.body.interface?.visibility, "interface_secret" in made.body], [200, "northwind", "private", false]);
  answers("a member without this right can't", await make("work-two", { as: "nadia" }), 403);
  answers("somebody from outside can't", await make("work-two", { body: { organization_id: "northwind" } }), 403);
  answers("the creator can change it", await change("PATCH", "work", "", listing, "omar"), 200);
  answers("... but not publish it", await change("POST", "work", "/publish", {}, "omar"), 403);
  answers("... nor see a new secret", await change("POST", "work", "/rotate-secret", {}, "omar"), 403);
  answers("a lead can publish it", await lena("POST", "/publish"), 200);
  check("a colleague sees it, others don't", [(await call("GET", "/v1/interfaces/work", { as: "nadia" })).status, (await call("GET", "/v1/interfaces/work", { as: "mira" })).status, (await call("GET", "/v1/interfaces/work")).status], [200, 404, 404]);
  check("... and finds it by organization", ids(await call("GET", "/v1/interfaces?organization_id=northwind", { as: "nadia" })), ["work"]);

  const nadia = (await control("people")).nadia.uuid;
  const access = (extra, audience = {}) => ({ access: { grants: [{ subject: { type: "account", id: nadia }, resources: [], permissions: ["read", "edit"] }, ...extra], audience: { mode: "restricted", include: [{ type: "team", id: "design" }], exclude: [], ...audience } } });
  answers("a member can't decide who may do what", await change("PUT", "work", "/organization-access", access([]), "omar"), 403);
  answers("a stranger can't either", await call("PUT", "/v1/interfaces/work/organization-access", { as: "mira", body: { revision: 3, ...access([]) } }), 403);
  answers("somebody who isn't in the organization can't get rights", await lena("PUT", "/organization-access", access([{ subject: { type: "account", id: "00000000-0000-4000-8000-000000000001" }, permissions: ["read"] }])), 422);
  answers("a right that doesn't exist", await lena("PUT", "/organization-access", access([{ subject: { type: "team", id: "design" }, permissions: ["fly"] }])), 422);
  answers("a personal interface has no such list", await change("PUT", "first", "/organization-access", access([])), 422);
  answers("a lead decides", await lena("PUT", "/organization-access", access([])), 200);
  check("who now may see and change it", [(await show("work", "nadia"))?.permissions?.edit, (await call("GET", "/v1/interfaces/work", { as: "omar" })).status], [true, 200]);

  // Another organization joins as a co-creator.
  const partner = await invite("work", "org:southwind", "lena");
  check("another organization is invited, and its lead sees that", (await call("GET", "/v1/me", { as: "petra" })).body.invites?.map((i) => [i.id, i.target_uuid]), [[partner, "org:southwind"]]);
  answers("... nobody else can accept for it", await call("POST", `/v1/invites/${partner}/accept`, { as: "omar", body: {} }), 403);
  answers("... its lead can", await call("POST", `/v1/invites/${partner}/accept`, { as: "petra", body: {} }), 200);
  check("... and may now change it, but not manage it", (({ edit, publish, manage }) => ({ edit, publish, manage }))((await show("work", "petra")).permissions), { edit: true, publish: true, manage: false });
  const away = (org, as) => change("DELETE", "work", `/organization-authors/${org}`, {}, as);
  answers("only a lead takes it away", await away("southwind", "petra"), 403);
  answers("an organization that isn't there", await away("nowhere", "lena"), 404);
  answers("taken away", await away("southwind", "lena"), 200);
  answers("... and out", await call("GET", "/v1/interfaces/work", { as: "petra" }), 404);
  answers("a personal account can't join an organization's interface", await call("POST", `/v1/invites/${await invite("work", "c:tomas", "lena")}/accept`, { as: "tomas", body: {} }), 403);
});

await part("Asking for a higher kind", async () => {
  const path = "/v1/interfaces/first/requests";
  const body = { kind: "verified", reason: "People know us" };
  const ask = await call("POST", path, { as: "mira", body });
  check("a request", [ask.status, ask.body.request?.kind, ask.body.created], [200, "verified", true]);
  check("... is in the list", (await call("GET", path, { as: "mira" })).body.requests?.map((r) => [r.kind, r.reason, r.status]), [["verified", "People know us", "pending"]]);
  for (const [what, wrong] of [["no reason", { kind: "verified" }], ["an unknown kind", { ...body, kind: "royal" }]]) answers(what, await call("POST", path, { as: "mira", body: wrong }), 400);
  for (const wrong of [[], "x", 42]) answers(`${JSON.stringify(wrong)} instead of a request`, await call("POST", path, { as: "mira", body: wrong }), 422);
  answers("no Idempotency-Key", await call("POST", path, { as: "mira", body, key: null }), 422);
  for (const method of ["GET", "POST"]) answers(`a stranger can't ${method}`, await call(method, path, { as: "yuki", ...(method === "POST" && { body }) }), 403);
  check("nobody can ask as somebody else", (await call("POST", path, { as: "mira", body: { ...body, kind: "trusted", actor_uuid: "00000000-0000-4000-8000-000000000003" } })).body.request?.actor_uuid, "00000000-0000-4000-8000-000000000001");
});

await part("Cells", async () => {
  const cells = { "x-cells-service-authorization": `Bearer ${process.env.INTERFACES_CELLS_LINK_TOKEN}` };
  await make("celled");
  const [link, unlink] = ["/v1/interfaces/celled/cells-link", "/v1/internal/cells/interfaces/celled/unlink"];
  const body = { cell_id: "cell-one", callback_url: "https://one.cells.example.com/interface-auth/callback", generation: 1 };
  const key = newKey();
  const linked = await call("POST", link, { as: "mira", body: { ...body, revision: 1 }, headers: cells, key });
  check("linked", [linked.status, linked.body.interface?.cell_broker], [200, { ...body, active: true }]);
  check("the same with the same key", (await call("POST", link, { as: "mira", body: { ...body, revision: 1 }, headers: cells, key })).body, linked.body);
  answers("without the secret of Cells", await call("POST", link, { as: "mira", body }), 403);
  answers("with a wrong one", await call("POST", link, { as: "mira", body, headers: { "x-cells-service-authorization": "Bearer wrong" } }), 403);
  answers("without a person", await call("POST", link, { body, headers: cells }), 401);
  answers("for a stranger", await call("POST", link, { as: "yuki", body, headers: cells }), 403);
  for (const [what, wrong] of [["no generation", { ...body, generation: 0 }], ["a bad cell", { ...body, cell_id: "a b" }], ["an address without https", { ...body, callback_url: "http://one.example.com/interface-auth/callback" }]]) answers(what, await call("POST", link, { as: "mira", body: wrong, headers: cells }), 422);
  answers("another cell with the same generation", await call("POST", link, { as: "mira", body: { ...body, cell_id: "cell-two" }, headers: cells }), 409);
  const off = { cell_id: body.cell_id, callback_url: body.callback_url, current_generation: 1, tombstone_generation: 2 };
  answers("unlinking without the secret", await call("POST", unlink, { body: off }), 403);
  answers("... with a person instead of it", await call("POST", unlink, { as: "mira", body: off }), 403);
  answers("... with a wrong number", await call("POST", unlink, { body: { ...off, tombstone_generation: 5 }, headers: cells }), 422);
  answers("... of another cell", await call("POST", unlink, { body: { ...off, cell_id: "cell-two" }, headers: cells }), 409);
  check("unlinked", (await call("POST", unlink, { body: off, headers: cells })).body, { status: "unlinked", revision: 3 });

  // Accounts did the work, or never got it, and the answer was lost. Unlinking finds out which.
  for (const [id, mode] of [["cell-lost", "lost"], ["cell-down", "down"]]) {
    await make(id);
    const answer = await withFaults([{ path: "/sync$", mode }], () => call("POST", `/v1/interfaces/${id}/cells-link`, { as: "mira", body, headers: cells }));
    answers(`a link whose answer from Accounts was ${mode}`, answer, 503, "accounts_unavailable");
    const done = await call("POST", `/v1/internal/cells/interfaces/${id}/unlink`, { body: off, headers: cells });
    check("... and unlinking asks Accounts what happened, and works", [done.status, done.body.status, (await asked("sync/reconcile$")).some((c) => c.body.interface_id === id)], [200, "unlinked", true]);
    check("... and nothing waits any more", (await show(id))?.pending_operation, null);
  }
});

await part("Accounts is down, slow or answers nonsense", async () => {
  await make("patient");
  const rename = async (name, key, copy = 0) => call("PATCH", "/v1/interfaces/patient", { as: "mira", body: { revision: await revision("patient"), name }, key, copy });
  for (const [mode, status] of [["down", 503], ["garbage", 502], ["error", 503]]) {
    const key = newKey();
    const body = { revision: await revision("patient"), name: `After ${mode}` };
    const save = (copy) => call("PATCH", "/v1/interfaces/patient", { as: "mira", body, key, copy });
    answers(`the save when Accounts has "${mode}"`, await withFaults([{ path: "/sync$", mode }], () => save(0)), status);
    check("... the old state stays, and the save waits", (({ name, pending_operation }) => [name !== body.name, pending_operation])(await show("patient")), [true, { action: "update", can_resume: true }]);
    answers("... another change has to wait too", await rename("Other", newKey()), 409);
    answers("... the same request at the other copy finishes it", await save(1), 200);
    check("... once", [(await show("patient")).name, (await show("patient")).revision], [body.name, body.revision + 1]);
  }

  // The answer with the new secret is lost. `resume` gets it without the first key.
  const before = await revision("patient");
  const lost = await withFaults([{ path: "/sync$", mode: "lost" }], () => call("POST", "/v1/interfaces/patient/rotate-secret", { as: "mira", body: { revision: before } }));
  answers("Accounts made a new secret, but its answer is lost", lost, 503);
  answers("a stranger can't resume it", await call("POST", "/v1/interfaces/patient/resume", { as: "yuki" }), 403);
  answers("no Idempotency-Key", await call("POST", "/v1/interfaces/patient/resume", { as: "mira", key: null }), 422);
  const key = newKey();
  const resumed = await call("POST", "/v1/interfaces/patient/resume", { as: "mira", key });
  check("its owner resumes it and gets the secret", [resumed.status, /^sif_secret_/.test(resumed.body.interface_secret), resumed.body.interface?.revision], [200, true, before + 1]);
  check("... the same again with the same key", (await call("POST", "/v1/interfaces/patient/resume", { as: "mira", key, copy: 1 })).body, resumed.body);
  check("resuming when nothing waits only shows the interface", (({ status, body }) => [status, body.interface?.revision, "interface_secret" in body])(await call("POST", "/v1/interfaces/patient/resume", { as: "mira" })), [200, before + 1, false]);
  answers("the key of another interface", await call("POST", "/v1/interfaces/first/resume", { as: "mira", key }), 409);

  await withFaults([{ path: "/v1/userinfo$", mode: "down" }], async () => {
    answers("nobody can sign in while Accounts is down", await call("GET", "/v1/me", { as: "mira" }), 503);
    answers("... but visitors see the catalog", await call("GET", "/v1/interfaces"), 200);
  });
  await withFaults([{ path: "/publishing$", mode: "down" }], async () => {
    answers("Organizations is down: personal interfaces work", await call("GET", "/v1/interfaces/first", { as: "mira" }), 200);
    answers("... the ones of an organization don't", await call("GET", "/v1/interfaces/work/history", { as: "lena" }), 503, "organizations_unavailable");
    answers("... and are never shown by mistake", await call("GET", "/v1/interfaces/work", { as: "nadia" }), 404);
    answers("... nor the list of organizations", await call("GET", "/v1/organizations", { as: "lena" }), 503);
  });

  await withFaults([{ path: "/v1/userinfo$", mode: "slow", ms: 4000 }], async () => {
    const busy = Array.from({ length: 30 }, (_, i) => (i % 3 ? call("GET", "/v1/interfaces/first/history", { as: "mira" }) : upload("files", random(1000), { as: "mira", name: `slow-${i}.bin` })));
    await sleep(2500);
    const times = [];
    for (let i = 0; i < 8; i++) {
      const start = Date.now();
      const [live, catalog] = await Promise.all([call("GET", "/readyz"), call("GET", "/v1/interfaces")]);
      times.push(live.status === 200 && catalog.status === 200 ? Date.now() - start : Infinity);
      await sleep(700);
    }
    check(`Accounts needs 4 seconds, with 30 requests waiting for it: /readyz and the catalog don't wait (slowest ${Math.max(...times)} ms)`, Math.max(...times) < 3000);
    const statuses = (await Promise.all(busy)).map((a) => a.status);
    check("... and they all get an answer; uploads over the limit of four are told to come back", statuses.filter((s, i) => s !== 200 && !(i % 3 === 0 && s === 429)), []);
  });
  const start = Date.now();
  const hanging = await withFaults([{ path: "/sync$", mode: "slow", ms: 40_000 }], () => rename("Never", newKey()));
  answers(`Accounts doesn't answer for 40 seconds: the save gives up after ${Math.round((Date.now() - start) / 1000)}`, hanging, 503, "accounts_unavailable");
});

await part("Every route: without sign-in, with somebody else's, and with wrong input", async () => {
  const body = { revision: 1, interface_id: "first", target: "c:tomas", name: "x", version: "1", assets: [], access: {}, kind: "verified", reason: "x" };
  const expired = { token: await token("mira", "expired") };
  const open = [/^\/health/, /^\/readyz$/, /\/availability\//, /^\/v1\/internal\/cells\//]; // no person needed
  for (const { method, path } of routes.filter((r) => !open.some((o) => o.test(r.path)))) {
    const place = path.replace("{org}", "southwind").replace("{upload}", "00000000-0000-4000-8000-999999999999").replace("/invites/{id}", "/invites/00000000-0000-4000-8000-999999999999").replace("{id}", "first") + (path.endsWith("/uploads") ? "?category=release" : "");
    const headers = { "x-filename": "x", "x-cells-service-authorization": `Bearer ${process.env.INTERFACES_CELLS_LINK_TOKEN}` };
    const more = { headers, ...(method !== "GET" && { body }) };
    const [none, old] = [await call(method, place, more), await call(method, place, { ...more, as: expired })];
    const publicRead = method === "GET" && /^\/v1\/interfaces(\/\{id\})?$/.test(path);
    check(`${method} ${path}: ${publicRead ? "a visitor sees only what is public, and" : "no sign-in and"} an expired one is refused`, [none.status, old.status], [publicRead ? (path.endsWith("}") ? 404 : 200) : 401, 401]);
  }
  // [method, path, why one of the three doesn't exist]. Everything else has to have all.
  const without = {
    "GET /health": "all", "GET /healthz": "all", "GET /readyz": "all", "GET /health/ready": "all", "GET /v1/interfaces/availability/{id}": "all",
    "GET /v1/me": "stranger wrong", "GET /v1/organizations": "stranger wrong", "GET /v1/people": "stranger wrong", // only about oneself
    "GET /v1/interfaces": "none stranger", "POST /v1/interfaces": "stranger", "GET /v1/interfaces/{id}": "none",
    "GET /v1/interfaces/{id}/readiness": "wrong", "GET /v1/interfaces/{id}/history": "wrong", "GET /v1/interfaces/{id}/requests": "wrong",
    "GET /v1/interfaces/{id}/invites": "wrong", "GET /v1/interfaces/{id}/uploads": "wrong", "POST /v1/internal/cells/interfaces/{id}/unlink": "none",
  };
  answers("readiness, for a stranger", await call("GET", "/v1/interfaces/first/readiness", { as: "yuki" }), 403);
  for (const { method, path } of routes) {
    const mine = seen.filter((s) => s.method === method && pattern(path).test(s.path));
    const has = { normal: mine.some((s) => s.status < 300), none: mine.some((s) => s.status === 401 && !s.signedIn), stranger: mine.some((s) => s.signedIn && [403, 404].includes(s.status)), wrong: mine.some((s) => [400, 404, 409, 413, 415, 422].includes(s.status)) };
    const skip = without[`${method} ${path}`] ?? "";
    const missing = Object.keys(has).filter((k) => !has[k] && !(skip === "all" ? k !== "normal" : skip.includes(k)));
    check(`covered: ${method} ${path} (${mine.length} requests)`, missing, []);
  }
});

await part("move-data", async () => {
  // The old server kept each file in a folder, named by its ID, and its path in the row.
  const old = "/old/data";
  const rows = [];
  const add = async (name, bytes, more = {}) => {
    const id = crypto.randomUUID();
    fs.writeFileSync(`${old}/${id}`, bytes);
    rows.push({ id, name, bytes });
    await sql(`INSERT INTO uploads(id,interface_id,filename,content_type,category,size,sha256,path) VALUES('${id}','first','${name.replaceAll("'", "''")}','application/octet-stream','release',${more.size ?? bytes.length},'${more.sha ?? sha256(bytes)}','/var/lib/old-server/files/${id}')`);
    return id;
  };
  const move = (more = "") => host(`server move-data --from /old/data${more}`);
  const waiting = async () => Number((await sql("SELECT count(*) FROM uploads WHERE object IS NULL"))[0][0]);
  const everything = async () => {
    const wrong = [];
    for (const { id, name, bytes } of rows) {
      const got = await call("GET", `/v1/interfaces/first/uploads/${id}`, { as: "mira" });
      if (got.status !== 200 || !got.bytes.equals(bytes)) wrong.push([name, got.status]);
    }
    return wrong;
  };
  // What refused and repeated uploads left behind is cleaned up after five minutes. Not today.
  await sql("UPDATE upload_reservations SET expires_at=now()-interval '1 second'");
  const uploadsBefore = await sql("SELECT id,filename,size,sha256,path FROM uploads ORDER BY id");
  fs.mkdirSync(old, { recursive: true });
  check("an empty folder, and no old files", (await move()).code, 0);

  await add("tool.zip", random(5_000_000));
  await add("one byte.txt", Buffer.from("x"));
  await add("Größe 100% 🤖 'quoted' ; $(x).bin", random(1000));
  await add("n".repeat(180), random(1000));
  await add("large.bin", random(20_000_000));
  fs.writeFileSync(`${old}/left-over.part`, "half a file");
  fs.mkdirSync(`${old}/lost+found`);
  const files = () => fs.readdirSync(old).sort().map((f) => [f, fs.statSync(`${old}/${f}`).mtimeMs, fs.statSync(`${old}/${f}`).size]);
  const folder = files();
  const lost = rows.at(-1);
  fs.renameSync(`${old}/${lost.id}`, "/old/away");
  const missing = await move();
  check("a missing file: it stops with an error that names it, and moves nothing", [missing.code !== 0, missing.output.includes(lost.id), await waiting()], [true, true, rows.length]);
  fs.renameSync("/old/away", `${old}/${lost.id}`);

  const damaged = Buffer.from(rows[0].bytes);
  damaged[4_000_000] ^= 1;
  fs.writeFileSync(`${old}/${rows[0].id}`, damaged);
  const bad = await move();
  check("a damaged file: it stops with an error that names it", [bad.code !== 0, bad.output.includes(rows[0].id)], [true, true]);
  check("... and the server doesn't give out the damaged one", (await call("GET", `/v1/interfaces/first/uploads/${rows[0].id}`, { as: "mira" })).status !== 200);
  fs.writeFileSync(`${old}/${rows[0].id}`, rows[0].bytes);
  folder.find((f) => f[0] === rows[0].id)[1] = fs.statSync(`${old}/${rows[0].id}`).mtimeMs;
  folder.find((f) => f[0] === lost.id)[1] = fs.statSync(`${old}/${lost.id}`).mtimeMs;

  const good = await move();
  check("with everything in place it works", [good.code, await waiting()], [0, 0]);
  check("... every file comes back byte for byte through the server", await everything(), []);
  const objects = (await stored()).files;
  check("a second run changes nothing", [(await move()).code, (await stored()).files], [0, objects]);
  check("the old folder is as it was", files(), folder);

  // Half a second for each row, so that there is a halfway.
  await sql("CREATE FUNCTION slow() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN PERFORM pg_sleep(0.5); RETURN NEW; END$$; CREATE TRIGGER slow BEFORE UPDATE ON uploads FOR EACH ROW EXECUTE FUNCTION slow()");
  for (let i = 0; i < 20; i++) await add(`many-${i}.bin`, random(3_000_000));
  await host("begin move-data --from /old/data");
  await until("a few files", async () => (await waiting()) <= 17, 60);
  await host("kill_job");
  const half = await waiting();
  check(`a run that is killed halfway, with ${half} of 20 files left`, half > 0 && half < 20);
  await sql("DROP TRIGGER slow ON uploads");
  check("the next run finishes it", [(await move()).code, await waiting(), await everything()], [0, 0, []]);
  await until("the clean-up of earlier uploads", async () => (await sql("SELECT count(*) FROM upload_reservations"))[0][0] === "0", 90);
  const all = await stored();
  check("nothing is there twice, and nothing unfinished is left", [all.files.length, all.unfinished], [Number((await sql("SELECT count(*) FROM uploads"))[0][0]), []]);
  const forgotten = await add("lost for ever.bin", random(10));
  fs.rmSync(`${old}/${forgotten}`);
  check("a file that is lost for ever: an error, until somebody accepts it by its ID", [(await move()).code !== 0, (await move(` --without ${forgotten}`)).code], [true, 0]);
  check("... which works only for a file that is really missing", (await move(` --without ${rows[0].id}`)).code !== 0);
  await sql(`DELETE FROM uploads WHERE id='${forgotten}'`);
  const after = await sql("SELECT id,filename,size,sha256,path FROM uploads ORDER BY id");
  check("the rows from before are unchanged", uploadsBefore.filter((r) => !after.some((a) => JSON.stringify(a) === JSON.stringify(r))), []);
  await sql(`UPDATE uploads SET object='uploads/nowhere' WHERE id='${rows[1].id}'`);
  check("a row whose file is not in storage: the last comparison finds it", (await move()).code !== 0);
});

await part("The logs", async () => {
  const lines = ((await host("logs 1")).output + (await host("logs 2")).output).split("\n").filter((l) => l.trim());
  const secrets = Object.entries(process.env).filter(([k]) => /KEY|TOKEN/.test(k)).map(([, v]) => v);
  check(`no secret and no token in ${lines.length} lines`, lines.filter((l) => /sif_secret_|eyJ|Bearer /.test(l) || secrets.some((s) => l.includes(s))).slice(0, 3), []);
  check("no crash", lines.filter((l) => /panicked/.test(l)).slice(0, 3), []);
});
finish();
