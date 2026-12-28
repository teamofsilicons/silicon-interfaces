// Plays Silicon Accounts and Silicon Organizations for the tests: made-up people, keys made at the
// start, and the same answers and refusals as the real ones for everything Interfaces asks.
// The tests steer it through /control: tokens, faults, and a list of the calls it got.
import http from "node:http";
import crypto from "node:crypto";

const PORT = Number(process.env.PORT || 8090);
const ISSUER = "https://accounts.teamofsilicons.com";
const INTERNAL = process.env.ACCOUNTS_INTERNAL_TOKEN;
const APPS = ["silicon-interfaces", "developer"];

// ---- people and organizations ----------------------------------------------------------------
const uuid = (n) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const person = (n, id, name, more = {}) => ({ uuid: uuid(n), id, display_name: name, kind: id.startsWith("si:") ? "silicon" : "carbon", pfp_url: `https://photos.example.com/${n}.png`, orgs: {}, ...more });
const people = {
  mira: person(1, "c:mira", "Mira Made-up"), // owns the interfaces
  tomas: person(2, "c:tomas", "Tomás 🌱"), // is invited
  yuki: person(3, "c:yuki", "Yuki Stranger", { pfp_url: "" }), // has nothing to do with them
  helper: person(4, "si:helper", "Helper"), // a Silicon
  lena: person(5, "c:lena.northwind", "Lena Lead", { orgs: { northwind: { admin: true, permissions: ["create", "read", "edit", "publish", "manage"] } } }),
  omar: person(6, "c:omar.northwind", "Omar Member", { orgs: { northwind: { teams: ["design"], permissions: ["create"] } } }),
  nadia: person(7, "c:nadia.northwind", "Nadia Reader", { orgs: { northwind: { permissions: [] } } }),
  petra: person(8, "c:petra.southwind", "Petra Partner", { orgs: { southwind: { admin: true, permissions: ["create", "read", "edit", "publish", "manage"] } } }),
  gone: person(9, "c:gone", "Signed Out", { signedOut: true }), // a good token, but signed out since
  vera: person(10, "c:vera", "Vera Verified", { verified: true }),
};
const orgs = { northwind: "Northwind", southwind: "Southwind" };
const findPerson = (id) => Object.values(people).find((p) => p.uuid === id || p.id === id);

// ---- keys and tokens -------------------------------------------------------------------------
const ours = crypto.generateKeyPairSync("ed25519");
const others = crypto.generateKeyPairSync("ed25519");
const b64 = (v) => Buffer.from(typeof v === "string" ? v : JSON.stringify(v)).toString("base64url");
function token(name, kind, aud) {
  const p = people[name];
  const now = Math.floor(Date.now() / 1000);
  const claims = { iss: ISSUER, sub: p.uuid, aud, iat: now, exp: now + 3600, kind: p.kind, id: p.id, fid: `family-${name}`, mid: `${aud}:${p.uuid}` };
  let key = ours.privateKey;
  if (kind === "expired") claims.exp = now - 600;
  if (kind === "wrong-app") claims.aud = "briefcase";
  if (kind === "two-apps") claims.aud = ["silicon-interfaces", "briefcase"];
  if (kind === "other-issuer") claims.iss = "https://accounts.example.com";
  if (kind === "id-token") delete claims.fid;
  if (kind === "forged") key = others.privateKey;
  const text = `${b64({ alg: "EdDSA", typ: "JWT", kid: "one" })}.${b64(claims)}`;
  if (kind === "unsigned") return `${b64({ alg: "none", typ: "JWT" })}.${b64(claims)}.`;
  return `${text}.${crypto.sign(null, Buffer.from(text), key).toString("base64url")}`;
}
/** The person a token of `aud` signs in, as the real services check it. */
function signedIn(req, aud) {
  const [head, body, signature] = (req.headers.authorization || "").replace(/^Bearer /, "").split(".");
  if (!signature || !crypto.verify(null, Buffer.from(`${head}.${body}`), ours.publicKey, Buffer.from(signature, "base64url"))) return;
  const claims = JSON.parse(Buffer.from(body, "base64url"));
  const p = findPerson(claims.sub);
  if (claims.exp * 1000 > Date.now() && [aud].flat().includes(claims.aud) && !p?.signedOut) return p;
}

// ---- what Accounts keeps about interfaces ----------------------------------------------------
class Refused extends Error {
  constructor(status, code, message = code) { super(message); this.status = status; this.code = code; }
}
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const interfaces = new Map(); // id -> the last accepted sync
const saves = new Map(); // `${id} ${key}` -> {input, answer, cancelled}
const tiers = [];
const SYNC = ["interface_id", "actor_uuid", "revision", "name", "logo_url", "kind", "app_ids", "redirect_uris", "allowed_origins", "cell_broker", "cell_broker_cleanup", "branding", "signin_config", "app_descriptions", "active", "rotate_secret"];

function checkSync(input, key) {
  if (!key) throw new Refused(400, "idempotency_key_required");
  const unknown = Object.keys(input).find((k) => !SYNC.includes(k));
  if (unknown) throw new Refused(400, "invalid_request", `unknown field ${unknown}`);
  if (input.app_ids.some((id) => ["silicon-accounts", "developer", "silicon-apps"].includes(id))) throw new Refused(400, "invalid_request", "That app can't be delegated.");
}
function sync(input, key) {
  checkSync(input, key);
  const actor = findPerson(input.actor_uuid);
  if (!actor) throw new Refused(404, "account_not_found");
  const place = `${input.interface_id} ${key}`;
  const saved = saves.get(place);
  if (saved) {
    if (!same(saved.input, input)) throw new Refused(409, "idempotency_key_reused");
    if (saved.cancelled) throw new Refused(409, "interface_sync_cancelled");
    return saved.answer;
  }
  const old = interfaces.get(input.interface_id);
  if (old && input.revision <= old.revision) throw new Refused(409, "interface_revision_conflict");
  const rank = ["unverified", "verified", "trusted"];
  if (rank.indexOf(input.kind) > rank.indexOf(old?.kind ?? "unverified") && !actor[input.kind]) throw new Refused(403, "interface_tier_not_allowed");
  const [last, next] = [old?.cell_broker, input.cell_broker];
  if (input.cell_broker_cleanup ? !next || next.active : last && (!next || next.generation < last.generation)) throw new Refused(409, "cell_broker_stale");
  const answer = { interface_id: input.interface_id, kind: input.kind, revision: input.revision };
  if (!old || input.rotate_secret) answer.interface_secret = `sif_secret_${crypto.randomBytes(24).toString("base64url")}`;
  interfaces.set(input.interface_id, input);
  saves.set(place, { input, answer });
  return answer;
}
function reconcile(input, key) {
  checkSync(input, key);
  const place = `${input.interface_id} ${key}`;
  const saved = saves.get(place);
  if (saved && !same(saved.input, input)) throw new Refused(409, "idempotency_key_reused");
  if (!saved) saves.set(place, { input, cancelled: true });
  return { status: saved && !saved.cancelled ? "committed" : "cancelled", revision: input.revision };
}
function acknowledge({ interface_id, key }) {
  const saved = saves.get(`${interface_id} ${key}`);
  if (!saved) throw new Refused(404, "sync_operation_not_found");
  delete saved.answer.interface_secret;
  return { acknowledged: true };
}
function askTier(id, input) {
  if (!interfaces.has(id)) throw new Refused(404, "interface_not_found");
  if (!["verified", "trusted"].includes(input.kind) || !String(input.reason ?? "").trim()) throw new Refused(400, "invalid_request", "Choose verified or trusted and give a reason.");
  const open = tiers.find((t) => t.actor_uuid === input.actor_uuid && t.kind === input.kind);
  if (open) return { request: open, created: false };
  tiers.push({ id: crypto.randomUUID(), interface_id: id, status: "pending", ...input });
  return { request: tiers.at(-1), created: true };
}

// ---- the addresses ---------------------------------------------------------------------------
const asked = [];
let faults = [];
const notes = {}; // what bash answered to the test program

function accounts(req, path, query, body) {
  const key = req.headers["idempotency-key"];
  if (path === "/.well-known/openid-configuration") return { issuer: ISSUER, authorization_endpoint: `${ISSUER}/authorize`, token_endpoint: `${ISSUER}/v1/oauth/token`, jwks_uri: `${ISSUER}/.well-known/jwks.json` };
  if (path === "/.well-known/jwks.json") return { keys: [{ ...ours.publicKey.export({ format: "jwk" }), kid: "one", use: "sig", alg: "EdDSA" }] };
  if (path === "/v1/userinfo") {
    const p = signedIn(req, APPS);
    if (!p) throw new Refused(401, "invalid_token");
    return { uuid: p.uuid, sub: p.uuid, id: p.id, kind: p.kind, display_name: p.display_name, pfp_url: p.pfp_url };
  }
  const inside = path.match(/^\/v1\/internal\/interfaces\/(.+)$/)?.[1];
  if (!inside) return;
  if (req.headers.authorization !== `Bearer ${INTERNAL}`) throw new Refused(401, "invalid_internal_token");
  const [what, id] = inside.split("/").map(decodeURIComponent);
  if (req.method === "POST" && inside === "sync") return sync(body, key);
  if (req.method === "POST" && inside === "sync/reconcile") return reconcile(body, key);
  if (req.method === "POST" && inside === "sync/ack") return acknowledge(body);
  if (what === "eligibility" || what === "accounts") {
    const p = findPerson(id);
    if (!p) throw new Refused(404, "account_not_found", "The account was not found.");
    return what === "accounts" ? { uuid: p.uuid, id: p.id, display_name: p.display_name, pfp_url: p.pfp_url } : { verified: !!p.verified, trusted: !!p.trusted };
  }
  if (id === "requests") return req.method === "POST" ? askTier(what, body) : { requests: tiers.filter((t) => t.interface_id === what && t.actor_uuid === query.get("actor_uuid")) };
}
function organizations(req, path, body) {
  const [, aud, rest] = path.match(/^\/v1\/integrations\/([^/]+)\/(.+)$/) ?? [];
  if (!aud) return;
  const p = signedIn(req, aud);
  if (!p) throw new Refused(401, "invalid_token");
  if (rest === "publishing") {
    return { account_uuid: p.uuid, organizations: Object.entries(p.orgs).map(([org_id, o]) => ({ org_id, name: orgs[org_id], logo_url: null, admin: !!o.admin, teams: o.teams ?? [], permissions: { interfaces: o.permissions } })) };
  }
  const [kind, id, action] = rest.split("/");
  if (!orgs[id]) throw new Refused(404, "organization_not_found");
  if (kind === "publishers") return { org_id: id, name: orgs[id] };
  if (kind === "orgs" && action === "publishing-policy" && req.method === "POST") {
    const subjects = [...body.grants.map((g) => g.subject), ...body.audience.include, ...body.audience.exclude];
    if (subjects.some((s) => (s.type === "account" ? !findPerson(s.id)?.orgs[id] : s.id !== "design"))) throw new Refused(422, "unknown_member");
    return { valid: true };
  }
}
function control(path, query, body) {
  if (path === "/control/token") return { token: token(query.get("person"), query.get("kind") ?? "good", query.get("aud") ?? "silicon-interfaces") };
  if (path === "/control/people") return people;
  // [{path: "regular expression", mode: "down|slow|error|garbage|lost", ms, times}], and [] ends them all.
  if (path === "/control/faults") return (faults = body.map((f) => ({ times: Infinity, ...f, path: new RegExp(f.path) }))).length;
  if (path === "/control/asked") return asked.filter((a) => new RegExp(query.get("path") ?? ".").test(`${a.method} ${a.path}`));
  if (path === "/control/host") return body === undefined ? { answer: notes[query.get("n")] ?? null } : ((notes[query.get("n")] = body), true);
}

http.createServer((req, res) => {
  const chunks = [];
  req.on("error", () => {});
  req.on("data", (c) => chunks.push(c)).on("end", async () => {
    const url = new URL(req.url, "http://localhost");
    const path = url.pathname;
    const text = Buffer.concat(chunks).toString();
    const send = (status, body) => res.writeHead(status, { "content-type": "application/json", "cache-control": "no-store" }).end(typeof body === "string" ? body : JSON.stringify(body));
    let answer;
    try {
      const body = !text ? undefined : path === "/control/host" ? text : JSON.parse(text);
      if (path.startsWith("/control/")) return send(200, control(path, url.searchParams, body));
      const record = { at: Date.now(), method: req.method, path, key: req.headers["idempotency-key"], body };
      asked.push(record);
      const fault = faults.find((f) => f.times > 0 && f.path.test(`${req.method} ${path}`));
      if (fault) fault.times--;
      if (fault?.mode === "down") return req.socket.destroy();
      if (fault?.mode === "garbage") return send(200, "<html>not what you asked for");
      if (fault?.mode === "error") throw new Refused(fault.status ?? 503, fault.code ?? "made_up_fault");
      if (fault?.mode === "slow") await new Promise((done) => setTimeout(done, fault.ms));
      answer = accounts(req, path, url.searchParams, body) ?? organizations(req, path, body);
      if (!answer) throw new Refused(404, "no_such_address");
      record.status = 200;
      // The work is done, but the answer never arrives: the next try has to get it.
      if (fault?.mode === "lost") return req.socket.destroy();
      send(200, answer);
    } catch (e) {
      if (!(e instanceof Refused)) console.error(req.method, path, e);
      send(e.status ?? 500, { error: { code: e.code ?? "stand_in_broken", message: e.message } });
    }
  });
}).listen(PORT, () => console.log(`stand-in for Accounts and Organizations on ${PORT}`));
process.on("SIGTERM", () => process.exit(0));
