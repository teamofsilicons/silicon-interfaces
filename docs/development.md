# Local development and acceptance

The stack uses an isolated PostgreSQL cluster and synthetic Accounts fixtures; email and provider delivery go to local mocks. It never uses the user's production Carbon or shared Silicon credentials.

```sh
python3 scripts/dev.py database
# Build Apps first if its current executable is missing:
# (cd ../silicon-apps && cargo build -p silicon-apps-server)
python3 scripts/dev.py accounts
# A stand-in for S3, which holds uploaded files until it stops:
docker run --rm -d -p 127.0.0.1:9090:9090 \
  -e COM_ADOBE_TESTING_S3MOCK_STORE_INITIAL_BUCKETS=interfaces-dev adobe/s3mock:4.7.0
python3 scripts/dev.py api
python3 scripts/dev.py site
python3 scripts/acceptance-api.py
```

The launcher retains private generated service credentials under ignored `.dev/` with mode 0600. Do not print, commit or copy these into documentation.

| Surface | Local URL |
| --- | --- |
| Accounts API | http://localhost:8759 |
| Accounts hosted pages | http://localhost:8760 |
| Developer portal | http://localhost:8765 |
| Apps API | http://localhost:8766 |
| Interfaces API | http://localhost:8670 |
| Organizations API, if you run it | http://localhost:8660 |
| Interfaces catalog | http://localhost:8671 |

The catalog's `SILICON_DEVELOPERS_URL` can point at the local developer portal. Its production default remains `https://developers.teamofsilicons.com`.

`python3 scripts/dev.py status` checks readiness without restarting processes. Running the Accounts launcher again stops and replaces only its own 8760 stack, applying current migrations; do this only after checking the live process and build state. API/site launchers refuse to duplicate a live but unhealthy process. Cargo builds do not restart the running registry automatically.
