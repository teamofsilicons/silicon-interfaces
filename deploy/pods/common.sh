# shellcheck shell=bash
# Everything the two test scripts share: it starts the neighbours, runs a test program from test/,
# does what that program asks for with the containers, and removes everything at the end.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.." || exit 1
name=tos-interfaces-pods
image="${IMAGE:-tos-interfaces-server}"
docker image inspect "$image" >/dev/null 2>&1 || { echo "First build the image: docker build -t $image ."; exit 2; }

remove_everything() {
  docker rm -fv $name-tests $name-copy1 $name-copy2 $name-job $name-stand-in $name-postgres $name-s3
  docker volume rm $name-old
  docker network rm $name
  docker rmi $name-test
} >/dev/null 2>&1
trap remove_everything EXIT
trap 'exit 130' INT TERM HUP
remove_everything

# Made-up values, only for these tests.
secrets=(
  -e INTERFACES_SEAL_KEY=made-up-seal-key-for-the-pod-tests
  -e ACCOUNTS_INTERNAL_TOKEN=made-up-internal-token-for-the-pod-tests
  -e INTERFACES_SITE_TOKEN=made-up-site-token-for-the-pod-tests
  -e INTERFACES_CELLS_LINK_TOKEN=made-up-cells-token-for-the-pod-tests
)
bucket=tos-interfaces-uploads
settings=(
  "${secrets[@]}"
  -e INTERFACES_DATABASE_URL=postgres://postgres@postgres:5432/interfaces
  -e SILICON_INTERFACES_BACKEND_URL=https://interfaces.example.com
  -e SILICON_ACCOUNTS_BACKEND_URL=http://localhost:8090
  -e SILICON_ORGANIZATIONS_BACKEND_URL=http://localhost:8090
  -e INTERFACES_UPLOADS_BUCKET=$bucket -e INTERFACES_S3_URL=http://s3:9090
  -e AWS_REGION=us-east-1 -e AWS_ACCESS_KEY_ID=made-up -e AWS_SECRET_ACCESS_KEY=made-up
  -e TRUSTED_PROXY_NETWORKS=127.0.0.0/8
)
# How a pod runs: nothing can be written but /tmp, no rights, little memory. All copies and the test
# program share the network of the stand-in, because the server takes http:// neighbours only at localhost.
pod=(--network "container:$name-stand-in" --read-only --tmpfs /tmp:size=64m --user 65532 --memory 256m --memory-swap 256m --cap-drop ALL
  --security-opt no-new-privileges)

# What a test program can ask for, by printing "HOST number command". Copy 2 listens on 8081.
start() { docker run -d --name "$name-copy$1" "${pod[@]}" "${settings[@]}" -e "INTERFACES_BIND=0.0.0.0:$((8079 + $1))" "$image" serve; }
stop() { docker kill -s TERM "$name-copy$1"; }
stopped() { docker wait "$name-copy$1"; docker inspect -f 'out of memory: {{.State.OOMKilled}}' "$name-copy$1"; }
remove() { docker rm -f "$name-copy$1"; }
logs() { docker logs "$name-copy$1"; }
idle() { # memory and processor use of each copy, once every ten seconds for two minutes
  for _ in $(seq 12); do docker stats --no-stream --format '{{.Name}} {{.MemUsage}} {{.CPUPerc}}' "$name-copy1" "$name-copy2"; sleep 9; done
}
freeze() { docker pause "$name-$1"; }
thaw() { docker unpause "$name-$1"; }
server() { docker run --rm --name $name-job "${pod[@]}" "${settings[@]}" -v $name-old:/old:ro "$image" "$@"; }
begin() { docker run -d --name $name-job "${pod[@]}" "${settings[@]}" -v $name-old:/old:ro "$image" "$@"; }
kill_job() { docker rm -f $name-job; }
answer() {
  docker exec -i $name-stand-in node -e \
    'fetch(`http://localhost:8090/control/host?n=${process.argv[1]}`,{method:"POST",body:require("fs").readFileSync(0)})' "$1"
}

run_tests() { # the program in test/
  docker build -q -t $name-test -f deploy/pods/test/Dockerfile . >/dev/null || exit 1
  docker network create $name >/dev/null && docker volume create $name-old >/dev/null || exit 1
  docker run -d --name $name-postgres --network $name --network-alias postgres -e POSTGRES_HOST_AUTH_METHOD=trust \
    -e POSTGRES_DB=interfaces postgres:17-alpine -c fsync=off >/dev/null || exit 1
  docker run -d --name $name-s3 --network $name --network-alias s3 adobe/s3mock:4.7.0 >/dev/null || exit 1
  docker run -d --name $name-stand-in --network $name "${secrets[@]}" $name-test node stand-in.mjs >/dev/null || exit 1
  for _ in $(seq 90); do docker exec $name-postgres pg_isready -qh 127.0.0.1 -U postgres && break; sleep 1; done
  docker run --rm --name $name-tests --network "container:$name-stand-in" -v $name-old:/old -e INTERFACES_UPLOADS_BUCKET=$bucket \
    "${secrets[@]}" $name-test node "$1" |
    while IFS= read -r line; do
      case "$line" in
        "HOST "*)
          read -r _ n command <<<"$line"
          { eval "$command" </dev/null 2>&1; echo "exit $?"; } | answer "$n" ;;
        *) printf '%s\n' "$line" ;;
      esac
    done
  return "${PIPESTATUS[0]}"
}
