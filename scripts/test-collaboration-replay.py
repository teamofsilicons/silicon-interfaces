#!/usr/bin/env python3
"""Exercise collaboration idempotency against the isolated local acceptance stack."""
import concurrent.futures
import importlib.util
import json
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("acceptance", ROOT / "scripts/acceptance-api.py")
assert spec and spec.loader
api = importlib.util.module_from_spec(spec)
spec.loader.exec_module(api)
api.service_secret = json.loads((ROOT / ".dev/runtime.json").read_text())["app_secret"]
owner = api.login("saketdev12@example.test")
guest = api.login("shubhastro2@example.test")
identifier = "qa-collab-" + uuid.uuid4().hex[:10]
interface = api.ok(api.I, "/v1/interfaces", {"interface_id": identifier, "name": "Collaboration replay", "app_ids": ["briefcase"]}, owner)["interface"]
base = "/v1/interfaces/" + identifier
for invalid in ([], "not-an-object", 42):
    assert api.request(api.I, base + "/requests", invalid, owner)[0] == 422, "Malformed request JSON must return a client error"
invite_body = {"target": "c:shubham"}
invite_key = str(uuid.uuid4())
with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
    results = list(pool.map(lambda _: api.ok(api.I, base + "/invites", invite_body, owner, invite_key), range(2)))
assert results[0] == results[1], "Concurrent invite retries must return one receipt"
invite = results[0]["invite"]
decline_key = str(uuid.uuid4())
decline_path = "/v1/invites/" + invite["id"] + "/decline"
assert api.ok(api.I, decline_path, {}, guest, decline_key) == {"declined": True}
assert api.ok(api.I, base + "/invites", invite_body, owner, invite_key) == results[0]
assert not any(x["id"] == invite["id"] for x in api.ok(api.I, "/v1/me", token=guest)["invites"]), "Old invite replay must not reopen a decline"
assert api.request(api.I, base + "/invites", {"target": "c:saket"}, owner, invite_key)[0] == 409
api.ok(api.I, base + "/invites", invite_body, owner)
accept_key = str(uuid.uuid4())
accept_path = "/v1/invites/" + invite["id"] + "/accept"
assert api.ok(api.I, accept_path, {}, guest, accept_key) == {"accepted": True}
assert api.ok(api.I, decline_path, {}, guest, decline_key) == {"declined": True}
interface = api.ok(api.I, base, token=owner)["interface"]
assert len(interface["creators"]) == 2, "Old decline replay must not remove a new acceptance"
leave_key = str(uuid.uuid4())
leave = {"revision": interface["revision"]}
assert api.ok(api.I, base + "/leave", leave, guest, leave_key) == {"left": True}
assert api.ok(api.I, base + "/leave", leave, guest, leave_key) == {"left": True}
assert api.ok(api.I, accept_path, {}, guest, accept_key) == {"accepted": True}
assert len(api.ok(api.I, base, token=owner)["interface"]["creators"]) == 1, "Old accept replay must not undo leave"
assert api.request(api.I, base, {"revision": interface["revision"], "name": "forbidden"}, guest, method="PATCH")[0] == 403
print("PASS: concurrent invite replay, key reuse, decline and acceptance replay, leave recovery, and post-leave permission")
