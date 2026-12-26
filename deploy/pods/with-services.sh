#!/usr/bin/env bash
# Runs a command with a throwaway PostgreSQL and a stand-in for S3 beside it, and removes both
# afterwards. The database tests need them:
#
#   deploy/pods/with-services.sh cargo test -p silicon-interfaces-server --locked -- --include-ignored
set -euo pipefail
name="tos-interfaces-services-$$"
cleanup() { docker rm -fv "$name-postgres" "$name-s3" >/dev/null 2>&1 || true; }
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

docker run -d --name "$name-postgres" -e POSTGRES_HOST_AUTH_METHOD=trust -p 127.0.0.1::5432 \
  postgres:18-alpine -c fsync=off -c max_connections=300 >/dev/null
docker run -d --name "$name-s3" -p 127.0.0.1::9090 adobe/s3mock:4.7.0 >/dev/null
port() { docker port "$1" "$2" | head -n1 | sed 's/.*://'; }
ready() {
  for _ in $(seq 60); do "$@" >/dev/null 2>&1 && return; sleep 1; done
  echo "not ready after a minute: $*" >&2; exit 1
}
s3="http://127.0.0.1:$(port "$name-s3" 9090)"
ready docker exec "$name-postgres" pg_isready -h 127.0.0.1 -U postgres
ready curl -fsS "$s3/"

export INTERFACES_TEST_ADMIN_URL="postgres://postgres@127.0.0.1:$(port "$name-postgres" 5432)/postgres"
export INTERFACES_TEST_S3_URL="$s3" AWS_REGION=us-east-1 AWS_ACCESS_KEY_ID=made-up AWS_SECRET_ACCESS_KEY=made-up
"$@"
