# Interfaces as pods

Last updated: 2026-12-29

A pod is one running copy of the server. It keeps nothing for itself, so any copy can answer any request and can stop at any moment. Records are in PostgreSQL, uploaded files in S3.

## What is here

| File | What it does |
| --- | --- |
| [`Dockerfile`](../../Dockerfile) | Builds the image: ARM Linux, only the server program, no shell, no administrator |
| [`deploy/pod.yaml`](../pod.yaml) | Tells the infrastructure what the pods need: settings, secrets by name, size |
| `test.sh IMAGE` | Runs both tests below against a finished image. The deploy does the same before anything goes live |
| `two-copies.sh` | Proves that two copies work as one server |
| `backend-test.sh` | Asks every address of the server at least once, and moves made-up old files |
| `common.sh` | Starts and removes the containers for both scripts |
| `test/` | The test programs, and a stand-in for Accounts and Organizations with made-up people |
| `with-services.sh` | A throwaway PostgreSQL and S3 for the Rust tests |

GitHub runs `test.sh` for every pull request into `staging` and every push to it: see [`backend.yml`](../../.github/workflows/backend.yml). A push to `staging` also stores the tested image. A merge of `staging` into `main` puts that image live, but only while the variable `SILICON_DEPLOYS` is `on`.

## Run it on your own computer

You need Docker, and nothing else. On a computer without an ARM processor the image is built for that one.

```sh
docker build -t tos-interfaces-server .
deploy/pods/test.sh tos-interfaces-server
```

Each check prints a line with `PASS`, or `FAIL` with what it expected and what came back. A script goes on after a failure and ends with an error. On GitHub, the failures and a summary also stand on the page of the run. It opens no ports on your computer and removes its containers at the end. Run one at a time: both use the same names, which start with `tos-interfaces-pods`.

`two-copies.sh` and `backend-test.sh` also run alone, and take the name of the image too.

## What the server can do

- `/server serve` answers requests. It never changes the tables, and says "not ready" while they are older than it needs.
- `/server migrate` brings the tables up to date. Run it once before an update.
- `/server move-data --from FOLDER` copies the uploaded files of the old server to S3. It only reads the folder and can run again.

## What surprises people

- **A new address needs a test.** `backend-test.sh` reads the list of addresses from the source, and fails when one was not asked as its owner, without a sign-in, as a stranger and with wrong input. Exceptions stand in a list in `test/backend.mjs`.
- **All containers share one network name.** The server accepts `http://` neighbours only at `localhost`, so both copies live in the network of the stand-in. That is why copy 2 listens on port 8081 here. Real pods all use 8080.
- **The connection to the database is encrypted here too,** as in the real pods. The test makes its own certificates when it starts, and puts the wrong authority first in the file.
- **The test program plays the load balancer.** It comes from 127.0.0.1, which is the trusted proxy here, and names a new made-up visitor every hundred requests, because a visitor gets 120 a minute.
- **A test program can't use Docker itself.** It prints `HOST number command`, and the script runs that function of `common.sh` and gives it the output.
- **Stopping takes at least three seconds.** A copy that is told to stop says so at `/readyz` and still answers for a moment, so that the load balancer can send people elsewhere. After 25 seconds it cuts off what still runs. An upload that is cut off can be sent again with the same key.
- **There are no live connections** (WebSocket or server-sent events) in Interfaces, so nothing here tests them.
