// What both test programs use: requests as a made-up person, checks that print one line each,
// a small Postgres client, a look into the file storage, and things only bash can do (`host`).
import http from "node:http";
import net from "node:net";
import crypto from "node:crypto";
import { Readable } from "node:stream";
import { isDeepStrictEqual } from "node:util";

export const copies = ["http://127.0.0.1:8080", "http://127.0.0.1:8081"];
const STAND_IN = "http://localhost:8090";
const S3 = `http://s3:9090/${process.env.INTERFACES_UPLOADS_BUCKET}`;
export const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
export const newKey = () => crypto.randomUUID();
export const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");

// ---- checks ----------------------------------------------------------------------------------
let passed = 0;
const failures = [];
const cut = (text, most) => (text.length > most ? `${text.slice(0, most)}...` : text);
// Even made-up secrets stay out of what we print, so that a real one never gets in either.
const secrets = Object.entries(process.env).filter(([name, value]) => /KEY|TOKEN/.test(name) && value).map(([, value]) => value);
const hide = (text) => secrets.reduce((t, s) => t.replaceAll(s, "(hidden)"), text).replace(/sif_secret_[\w-]*|eyJ[\w.-]*|Bearer \S+/g, "(hidden)");
const short = (v) => cut(hide((typeof v === "string" ? v : JSON.stringify(v)) ?? "nothing"), 400);
/** GitHub shows this on the page of the run, also to somebody who can't open the log. */
function mark(kind, text) {
  if (process.env.GITHUB_ACTIONS) console.log(`::${kind}::${text.replace(/%/g, "%25").replace(/\r/g, "%0D").replace(/\n/g, "%0A")}`);
}
export function check(name, came, ...wanted) {
  const expected = wanted.length ? wanted[0] : true;
  if (isDeepStrictEqual(came, expected)) { passed++; console.log(`PASS  ${name}`); return true; }
  failures.push([name, short(expected), short(came)]);
  console.log(`FAIL  ${name}: expected ${short(expected)}, came back ${short(came)}`);
  return false;
}
/** Checks an answer's status, and the error code when one is given. */
export function answers(name, answer, status, code) {
  const came = code ? `${answer.status} ${answer.body?.error?.code}` : answer.status;
  if (came === (code ? `${status} ${code}` : status)) return check(name, true);
  return check(name, `${answer.status} ${short(answer.body?.error ?? answer.body)}`, `${status}${code ? ` ${code}` : ""}`);
}
/** One part of the test. When it breaks, that is one failure and the next part still runs. */
export async function part(name, run) {
  console.log(`\n${name}`);
  try { await run(); } catch (e) { check(`${name}: runs to its end`, `${e.message} (${e.stack?.split("\n")[1]?.trim()})`, "no error"); }
}
export function finish() {
  console.log(`\n${passed} passed, ${failures.length} failed`);
  for (const [name] of failures) console.log(`  failed: ${name}`);
  if (failures.length || !passed) {
    const most = Math.max(30, Math.floor(1300 / Math.max(1, failures.length) / 3)); // 1,500 characters are shown
    const lines = failures.map(([name, expected, came]) => `${cut(name, most)}: expected ${cut(expected, most)}, came back ${cut(came, most)}`);
    mark("error", [`${process.argv[1].split("/").at(-1)}: ${passed} passed, ${failures.length} failed`, ...lines].join("\n"));
  }
  process.exit(failures.length || !passed ? 1 : 0); // a test that checked nothing has not passed
}
/** Waits until `ask` gives something true, and returns that. */
export async function until(what, ask, seconds = 60) {
  const end = Date.now() + seconds * 1000;
  for (;;) {
    const got = await Promise.resolve().then(ask).catch(() => false);
    if (got) return got;
    if (Date.now() > end) throw new Error(`still waiting for ${what} after ${seconds} s`);
    await sleep(200);
  }
}

// ---- requests --------------------------------------------------------------------------------
const tokens = new Map();
export async function token(person, kind = "good", aud = "silicon-interfaces") {
  const name = `${person} ${kind} ${aud}`;
  if (!tokens.has(name)) tokens.set(name, (await control(`token?person=${person}&kind=${kind}&aud=${aud}`)).token);
  return tokens.get(name);
}
// This program plays the proxy in front of the copies, which adds the visitor's address. A visitor gets 120
// requests a minute, so a new one takes over before that.
let sent = 0;
const visitor = () => `198.18.${Math.floor(sent / 100) % 250}.${(Math.floor(sent++ / 100 / 250) % 250) + 1}`;
export const seen = []; // every request with its status, for the list of covered routes

/**
 * `as`: a person's name, or a whole token as {token}. `body` is sent as JSON; `raw` as it is, and
 * without a length when it is a generator. `key`: the Idempotency-Key; by default a new one for
 * every change, null for none. Every request gets its own connection. A lost one is status 0.
 */
export async function call(method, path, { as, body, raw, key, headers = {}, copy = 0, base = copies[copy], signal } = {}) {
  const h = { "x-forwarded-for": visitor() };
  if (as) h.authorization = `Bearer ${as.token ?? (await token(as))}`;
  if (key !== null && method !== "GET") h["idempotency-key"] = key ?? newKey();
  const sending = body === undefined ? raw : Buffer.from(JSON.stringify(body));
  if (body !== undefined) h["content-type"] = "application/json";
  if (Buffer.isBuffer(sending)) h["content-length"] = sending.length;
  const answer = await new Promise((done) => {
    const lost = (e) => done({ status: 0, headers: {}, bytes: Buffer.alloc(0), body: { error: { code: e.code ?? e.message } } });
    const request = http.request(base, { path, method, headers: { ...h, ...headers }, agent: false, timeout: 120_000, signal });
    request.on("error", lost).on("timeout", () => request.destroy(new Error("no answer for two minutes")));
    request.on("response", (response) => {
      const chunks = [];
      response.on("error", lost).on("data", (c) => chunks.push(c)).on("end", () => {
        const bytes = Buffer.concat(chunks);
        let json = bytes.toString();
        try { json = JSON.parse(json); } catch { /* a file, or a plain text */ }
        done({ status: response.statusCode, headers: response.headers, bytes, body: json });
        request.destroy();
      });
    });
    if (sending?.[Symbol.asyncIterator]) Readable.from(sending).on("error", (e) => request.destroy(e)).pipe(request);
    else request.end(sending);
  });
  seen.push({ method, path: path.split("?")[0], status: answer.status, signedIn: !!as });
  return answer;
}
/** A file for `POST /uploads`: its name goes in a header, percent-encoded. */
export const upload = (id, bytes, { name = "file.bin", type = "application/octet-stream", category = "release", headers, ...more } = {}) =>
  call("POST", `/v1/interfaces/${id}/uploads?category=${category}`, { raw: bytes, ...more, headers: { "content-type": type, "x-filename": encodeURIComponent(name), ...headers } });
/** The path of an address that the server gave out. */
export const pathOf = (url) => new URL(url).pathname;

export async function control(path, body) {
  const answer = await fetch(`${STAND_IN}/control/${path}`, body === undefined ? {} : { method: "POST", body: JSON.stringify(body) });
  if (!answer.ok) throw new Error(`stand-in: ${path} ${answer.status} ${await answer.text()}`);
  return answer.json();
}
/** Runs `run` while the stand-in misbehaves. */
export async function withFaults(faults, run) {
  await control("faults", faults);
  try { return await run(); } finally { await control("faults", []); }
}
export const asked = (path) => control(`asked?path=${encodeURIComponent(path)}`);

/** Asks the script around this program to do something with the containers, and gives its output. */
let hostCalls = 0;
export async function host(command) {
  const n = ++hostCalls;
  console.log(`HOST ${n} ${command}`);
  const text = await until(`"${command}"`, async () => (await control(`host?n=${n}`)).answer, 240);
  const [, output, code] = text.match(/^([^]*)exit (\d+)\s*$/);
  return { output, code: Number(code) };
}
export const ready = (copy) => until(`copy ${copy + 1}`, async () => (await fetch(`${copies[copy]}/readyz`)).status === 200, 90);

// ---- the file storage ------------------------------------------------------------------------
export const makeBucket = () => until("the file storage", async () => [200, 409].includes((await fetch(S3, { method: "PUT" })).status), 90);
/** The names of all stored files, and of all unfinished ones. */
export async function stored() {
  const names = async (query) => [...(await (await fetch(`${S3}?${query}`)).text()).matchAll(/<Key>(.*?)<\/Key>/g)].map((m) => m[1]);
  return { files: await names("list-type=2&max-keys=1000"), unfinished: await names("uploads") };
}
export const putObject = (name, bytes) => fetch(`${S3}/${name}`, { method: "PUT", body: bytes });

// ---- Postgres --------------------------------------------------------------------------------
/** Runs SQL as the database's owner and gives the rows as lists of texts. */
export function sql(text) {
  return new Promise((done, failed) => {
    const socket = net.connect(5432, "postgres");
    const send = (type, body) => {
      const length = Buffer.alloc(4);
      length.writeInt32BE(body.length + 4);
      socket.write(Buffer.concat([Buffer.from(type), length, body]));
    };
    const rows = [];
    let data = Buffer.alloc(0), asked = false, error;
    socket.on("connect", () => send("", Buffer.concat([Buffer.from([0, 3, 0, 0]), Buffer.from("user\0postgres\0database\0interfaces\0application_name\0tests\0\0")])));
    socket.on("error", failed);
    socket.on("data", (more) => {
      data = Buffer.concat([data, more]);
      while (data.length >= 5 && data.length > data.readInt32BE(1)) {
        const end = data.readInt32BE(1) + 1;
        const [type, body] = [String.fromCharCode(data[0]), data.subarray(5, end)];
        data = data.subarray(end);
        if (type === "E") error = new Error(`${body.toString().replaceAll("\0", " ")} in: ${text}`);
        if (type === "D") {
          const row = [];
          for (let i = 0, at = 2; i < body.readInt16BE(0); i++) {
            const size = body.readInt32BE(at);
            row.push(size < 0 ? null : body.toString("utf8", at + 4, at + 4 + size));
            at += 4 + Math.max(size, 0);
          }
          rows.push(row);
        }
        if (type === "Z" && !asked) { asked = true; send("Q", Buffer.from(`${text}\0`)); }
        else if (type === "Z") { socket.end(); error ? failed(error) : done(rows); }
      }
    });
  });
}

// ---- made-up files ---------------------------------------------------------------------------
/** A real PNG of one colour. */
export async function png(width = 4, height = 4, red = 200) {
  const { deflateSync, crc32 } = await import("node:zlib");
  const chunk = (type, body) => {
    const out = Buffer.alloc(12 + body.length);
    out.writeUInt32BE(body.length);
    out.write(type, 4, "latin1");
    body.copy(out, 8);
    out.writeUInt32BE(crc32(out.subarray(4, 8 + body.length)), 8 + body.length);
    return out;
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width); head.writeUInt32BE(height, 4); head.set([8, 2], 8);
  const line = Buffer.concat([Buffer.from([0]), Buffer.alloc(width * 3, red)]);
  const pixels = deflateSync(Buffer.concat(Array(height).fill(line)));
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", head), chunk("IDAT", pixels), chunk("IEND", Buffer.alloc(0))]);
}
export const random = (size) => crypto.randomBytes(size);
