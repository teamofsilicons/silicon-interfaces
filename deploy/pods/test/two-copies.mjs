// Two copies of the server beside one database and one file storage. See ../README.md.
// Live connections don't exist in Interfaces, so there is nothing to test about them.
import os from "node:os";
import { answers, asked, call, check, control, copies, finish, host, makeBucket, newKey, part, pathOf, random, ready, sha256, sleep, sql, stored, until, upload, withFaults } from "./tools.mjs";

const [ONE, TWO] = [0, 1];
const create = (id, more) => call("POST", "/v1/interfaces", { as: "mira", body: { interface_id: id, name: `Interface ${id}`, app_ids: ["briefcase"] }, ...more });
const read = async (id, copy = ONE) => (await call("GET", `/v1/interfaces/${id}`, { as: "mira", copy })).body.interface;
const probe = (copy) => call("GET", "/readyz", { copy }).then((a) => a.status);
const kept = {}; // files that must be there until the end: path -> checksum

await part("Starting", async () => {
  await makeBucket();
  const early = await host("start 1").then(() => sleep(3000)).then(() => probe(ONE));
  check("before migrate, a copy is not ready", early, 503);
  check("a copy never changes the database's tables itself", await sql("SELECT count(*) FROM pg_tables WHERE schemaname='public'"), [["0"]]);
  await host("remove 1");
  check("migrate works on an empty database", (await host("server migrate")).code, 0);
  const again = await Promise.all([host("server migrate"), sleep(100)]);
  check("migrate can run again", again[0].code, 0);
  await Promise.all([host("start 1"), host("start 2")]);
  await Promise.all([ready(ONE), ready(TWO)]);
  check("two copies with a read-only disk are ready", true);
});

await part("What copy 1 saves, copy 2 reads at once", async () => {
  const key = newKey();
  const made = await create("alpha", { key });
  answers("copy 1 creates an interface", made, 200);
  check("copy 2 has it", (await read("alpha", TWO)).name, "Interface alpha");
  check("the same request with the same key at copy 2 gives the same answer, with the same secret", (await create("alpha", { key, copy: TWO })).body, made.body);
  answers("the same key for something else at copy 2 is refused", await create("other", { key, copy: TWO }), 409);

  const twin = newKey();
  const [a, b] = await Promise.all([create("twins", { key: twin }), create("twins", { key: twin, copy: TWO })]);
  answers("the same request at both copies at the same moment: copy 1", a, 200);
  check("... and copy 2 gives the same answer", b.body, a.body);
  check("... and Accounts saw one save", new Set((await asked("POST .*/sync$")).filter((c) => c.body.interface_id === "twins").map((c) => c.key)).size, 1);

  const change = (name, copy) => call("PATCH", "/v1/interfaces/alpha", { as: "mira", body: { revision: 1, name }, copy });
  const both = await Promise.all([change("First", ONE), change("Second", TWO)]);
  check("two changes of the same revision at both copies: one wins, the other is refused", both.map((x) => x.status).sort(), [200, 409]);
  check("... and both copies show the winner", [(await read("alpha")).name, (await read("alpha", TWO)).name], Array(2).fill(both.find((x) => x.status === 200)?.body.interface.name));

  const [bytes, fileKey] = [random(3_000_000), newKey()];
  const first = await upload("alpha", bytes, { as: "mira", key: fileKey, name: "tool 1.zip" });
  answers("copy 1 stores a file", first, 200);
  const path = pathOf(first.body.upload.url);
  check("copy 2 gives it back byte for byte", (await call("GET", path, { as: "mira", copy: TWO })).bytes.equals(bytes));
  check("the same upload with the same key at copy 2 gives the same answer", (await upload("alpha", bytes, { as: "mira", key: fileKey, name: "tool 1.zip", copy: TWO })).body, first.body);
  answers("the same key for another file at copy 2 is refused", await upload("alpha", random(10), { as: "mira", key: fileKey, name: "tool 1.zip", copy: TWO }), 409);
  kept[path] = sha256(bytes);
  const big = random(150_000_000);
  const large = await upload("alpha", big, { as: "mira", name: "large.bin" });
  answers("a file of 150 MB passes a copy with 256 MB of memory and 64 MB of /tmp", large, 200);
  if (large.status === 200) {
    kept[pathOf(large.body.upload.url)] = sha256(big);
    check("... and copy 2 gives it back byte for byte", sha256((await call("GET", pathOf(large.body.upload.url), { as: "mira", copy: TWO })).bytes), sha256(big));
  }

  const invite = await call("POST", "/v1/interfaces/alpha/invites", { as: "mira", body: { target: "c:tomas" } });
  answers("an invitation sent at copy 1", invite, 200);
  answers("... is accepted at copy 2", await call("POST", `/v1/invites/${invite.body.invite.id}/accept`, { as: "tomas", body: {}, copy: TWO }), 200);
  check("... and copy 1 knows both creators", (await read("alpha")).creators.map((c) => c.id), ["c:mira", "c:tomas"]);
});

await part("120 requests a minute for each visitor, counted over both copies", async () => {
  const path = "/v1/interfaces/availability/free-id";
  const count = async (requests) => {
    const statuses = (await Promise.all(requests.map((r, i) => call("GET", path, { copy: i % 2, ...r })))).map((a) => a.status);
    return [200, 429].map((s) => statuses.filter((x) => x === s).length);
  };
  const via = (address) => ({ headers: { "x-forwarded-for": address } });
  check("130 requests of one visitor, spread over both copies: 120 pass", await count(Array(130).fill(via("203.0.113.1"))), [120, 10]);
  const refused = await call("GET", path, { ...via("203.0.113.1"), copy: TWO });
  answers("the next one is refused", refused, 429, "rate_limited");
  check("... and says how long to wait", Number(refused.headers["retry-after"]) >= 1 && Number(refused.headers["retry-after"]) <= 60);
  answers("another visitor still gets through", await call("GET", path, via("203.0.113.2")), 200);
  answers("naming another address does not help: the proxy's own entry counts", await call("GET", path, via("203.0.113.77, 203.0.113.1")), 429);
  answers("the health check of the load balancer is not counted", await call("GET", "/readyz", via("203.0.113.1")), 200);
  // From this container's own address instead of the trusted proxy's 127.0.0.1.
  const own = Object.values(os.networkInterfaces()).flat().find((i) => i.family === "IPv4" && !i.internal).address;
  const outside = Array.from({ length: 130 }, (_, i) => ({ ...via(`203.0.113.${i + 100}`), base: `http://${own}:${8080 + (i % 2)}` }));
  check("somebody who isn't the proxy can't choose an address: 130 invented ones, 120 pass", await count(outside), [120, 10]);
  const site = (token) => ({ headers: { "x-forwarded-for": "203.0.113.3", "x-interfaces-site-token": token, "x-interfaces-visitor": "203.0.113.1" } });
  answers("the public site with its secret names its visitor, who is over the limit", await call("GET", path, site(process.env.INTERFACES_SITE_TOKEN)), 429);
  answers("... and with a wrong secret it can't", await call("GET", path, site("wrong")), 200);
});

/** An upload that sends `bytes` and then nothing more, until `end` is called. */
function stuck(copy, bytes, key, id = "alpha") {
  let end;
  const waiting = new Promise((done) => (end = done));
  const answer = upload(id, (async function* () { yield bytes; await waiting; })(), { as: "mira", key, copy, name: "stuck.bin" });
  return { answer, end };
}
const slots = async () => (await sql("SELECT count(*) FILTER (WHERE active), count(*) FROM upload_reservations"))[0].map(Number);

await part("Timed work happens once", async () => {
  await withFaults([{ path: "/sync/ack$", mode: "slow", ms: 700 }], async () => {
    await Promise.all(Array.from({ length: 8 }, (_, i) => create(`timed-${i}`, { copy: i % 2 })));
    await until("all acknowledgements", async () => (await sql("SELECT count(*) FROM operations WHERE NOT accounts_acknowledged"))[0][0] === "0", 90);
  });
  await sleep(65_000); // each copy looks once a minute for what another one left behind
  const keys = (await asked("/sync/ack$")).map((c) => c.body.key);
  check("Accounts got one acknowledgement for each save, not one from each copy", [keys.length, new Set(keys).size], Array(2).fill(Number((await sql("SELECT count(*) FROM operations"))[0][0])));

  // Leftovers as a crashed copy leaves them: a reservation that is over, with an unfinished and a finished object.
  const broken = [stuck(ONE, random(9_000_000), newKey()), stuck(TWO, random(9_000_000), newKey())];
  await until("both uploads", async () => (await slots())[0] === 2, 20);
  await sleep(1500);
  await Promise.all([host("remove 1"), host("remove 2")]);
  broken.forEach((b) => b.end());
  await Promise.all(broken.map((b) => b.answer));
  check("two copies that were killed leave two reservations", (await slots())[1] >= 2);
  await sql("UPDATE upload_reservations SET expires_at=now()-interval '1 second'");
  await Promise.all([host("start 1"), host("start 2")]);
  await Promise.all([ready(ONE), ready(TWO)]);
  await until("the clean-up", async () => (await slots())[1] === 0, 150);
  check("the clean-up removes them", true);
  await sleep(1000);
  const { files, unfinished } = await stored();
  check("... and what they left in the file storage: one file for each upload, nothing unfinished", [files.length, unfinished], [Number((await sql("SELECT count(*) FROM uploads"))[0][0]), []]);
});

await part("SIGTERM to copy 1 in the middle of requests", async () => {
  await create("beta");
  const [cutKey, cutBytes] = [newKey(), random(9_000_000)];
  const cut = stuck(ONE, cutBytes, cutKey);
  const slowBytes = random(9_000_000);
  const slow = upload("beta", (async function* () { for (let i = 0; i < 9; i++) { yield slowBytes.subarray(i * 1e6, (i + 1) * 1e6); await sleep(700); } })(), { as: "mira", name: "slow.bin" });
  await until("both uploads", async () => (await slots())[0] === 2, 20);
  answers("two uploads at copy 1 take the two places of both copies", await upload("beta", random(10), { as: "mira", copy: TWO }), 429, "upload_busy");

  // Ten people work all the time. Like a load balancer, this asks /readyz and avoids a copy that says no.
  const [health, results, inside] = [[], [], []];
  let [open, working, stopping] = [true, true, false];
  const watch = (async () => {
    while (working) {
      const status = await probe(ONE);
      if (health.at(-1) !== status) health.push(status);
      if (status !== 200) open = false;
      await sleep(100);
    }
  })();
  const people = Array.from({ length: 10 }, async (_, i) => {
    for (let n = 0; working; n++) {
      const copy = open && i % 2 === 0 ? ONE : TWO;
      const request = n % 3 === 0 ? call("POST", "/v1/interfaces", { as: "mira", copy, body: { interface_id: `load-${i}-${n}`, name: "Load", app_ids: ["dm"] } }) : call("GET", "/v1/me", { as: "mira", copy });
      const answer = await request;
      results.push(answer);
      if (copy === ONE && stopping) inside.push(answer);
    }
  });
  await control("faults", [{ path: "/v1/userinfo$", mode: "slow", ms: 1200 }]);
  await sleep(2500);
  stopping = true;
  const start = Date.now();
  const stop = host("stop 1");
  const finished = await stop.then(() => host("stopped 1"));
  const seconds = (Date.now() - start) / 1000;
  await sleep(2500);
  working = false;
  await Promise.all([watch, ...people]);
  await control("faults", []);

  const failed = results.filter((r) => r.status !== 200);
  check(`none of ${results.length} requests fails, ${inside.length} of them at copy 1 while it stopped`, failed.map((r) => [r.status, r.body?.error?.code]), []);
  check("some requests were running in copy 1 when it was told to stop", inside.length > 0);
  check("copy 1 says 503 at /readyz before it stops answering", health, [200, 503, 0]);
  check(`copy 1 ends by itself without an error, within 30 seconds (${seconds.toFixed(1)})`, [finished.output.trim().split("\n"), seconds < 30], [["0", "out of memory: false"], true]);
  answers("an upload that keeps coming is finished", await slow, 200);
  const lost = await Promise.race([cut.answer, sleep(3000).then(() => ({ status: "still open" }))]);
  check(`the upload that got stuck is cut off (${lost.status} ${lost.body?.error?.code})`, lost.status !== 200 && lost.status !== "still open");
  check("... and its place is free at once", (await slots())[0], 0);
  const repeated = await upload("alpha", cutBytes, { as: "mira", key: cutKey, copy: TWO, name: "stuck.bin" });
  answers("... and it can be repeated with the same key at copy 2", repeated, 200);
  cut.end();
  if (repeated.status === 200) kept[pathOf(repeated.body.upload.url)] = sha256(cutBytes);
  answers("copy 2 carries on", await create("after-stop", { copy: TWO }), 200);
  await host("remove 1");
});

await part("Both are removed and started again, with nothing kept", async () => {
  const key = newKey();
  let made;
  await withFaults([{ path: "/sync/ack$", mode: "down" }], async () => {
    made = await create("omega", { key, copy: TWO });
    await host("remove 2");
  });
  const state = async (copy) => {
    const get = async (path) => (await call("GET", path, { as: "mira", copy })).body;
    return Promise.all(["/v1/interfaces?mine=true", "/v1/interfaces/alpha/uploads", "/v1/interfaces/alpha/invites", "/v1/interfaces/alpha/history", "/v1/people"].map(get));
  };
  const rows = await sql("SELECT interface_id,state::text,revision FROM interfaces ORDER BY 1");
  await Promise.all([host("start 1"), host("start 2")]);
  await Promise.all([ready(ONE), ready(TWO)]);
  const [one, two] = [await state(ONE), await state(TWO)];
  check("both show the same", one, two);
  check("every interface is there", [one[0].interfaces?.length, await sql("SELECT interface_id,state::text,revision FROM interfaces ORDER BY 1")], [rows.length, rows]);
  for (const [path, sum] of Object.entries(kept)) check(`the file ${path.slice(-12)} is there, byte for byte`, sha256((await call("GET", path, { as: "mira", copy: TWO })).bytes), sum);
  check("a save from before can be repeated and still gives its secret", (await create("omega", { key })).body, made.body);
  // The removed copy may have claimed it for a minute, and the others look once a minute.
  await until("the late acknowledgement", async () => (await asked("/sync/ack$")).some((c) => c.body.interface_id === "omega" && c.status === 200), 150);
  check("an acknowledgement that was still due is sent after the start", true);
});

await part("At rest", async () => {
  await sleep(5000);
  const samples = (await host("idle")).output.trim().split("\n").map((l) => l.split(" "));
  const use = ["copy1", "copy2"].map((copy) => {
    const mine = samples.filter(([name]) => name.endsWith(copy));
    if (!mine.length) return `${copy} not measured`;
    const memory = mine.map(([, used]) => used).sort((a, b) => parseFloat(b) - parseFloat(a))[0];
    return `${copy} at most ${memory} of memory, ${(mine.reduce((sum, s) => sum + parseFloat(s.at(-1)), 0) / mine.length).toFixed(2)} % of one processor on average`;
  });
  console.log(`at rest for two minutes: ${use.join("; ")}`); // test.sh repeats this line
  const logs = (await host("logs 1")).output + (await host("logs 2")).output;
  const lines = logs.split("\n").filter((l) => l.trim());
  const json = (line) => { try { return !!JSON.parse(line); } catch { return false; } };
  check("the logs are JSON lines", lines.filter((l) => !json(l)).slice(0, 3), []);
  const secrets = Object.entries(process.env).filter(([k]) => /KEY|TOKEN/.test(k)).map(([, v]) => v);
  check("... without a secret or a token", lines.filter((l) => /sif_secret_|eyJ|Bearer /.test(l) || secrets.some((s) => l.includes(s))).slice(0, 3), []);
  check("... and nothing went wrong unexpectedly", lines.filter((l) => /panicked|"level":"ERROR"/i.test(l)).slice(0, 3), []);
});
finish();
