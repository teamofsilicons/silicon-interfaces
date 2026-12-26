#!/usr/bin/env bash
# All backend tests against a finished image: deploy/pods/test.sh IMAGE
# It ends with 0 only if every test passed. The deploy workflow runs it before anything goes live.
cd "$(dirname "$0")" || exit 1
[ $# -eq 1 ] || { echo "Say which image to test: $0 IMAGE"; exit 2; }
log="$(mktemp)"
trap 'rm -f "$log"' EXIT

mark() { # KIND TEXT: a line that GitHub shows on the page of the run, also without the log
  local text="$2"
  if [ -n "${GITHUB_ACTIONS:-}" ]; then
    text="${text//'%'/%25}" text="${text//$'\r'/%0D}"
    text="::$1::${text//$'\n'/%0A}"
  fi
  printf '%s\n' "$text"
}

failed=0 summary=""
for test in two-copies backend-test; do
  echo "== $test"
  "./$test.sh" "$1" 2>&1 | tee "$log"
  [ "${PIPESTATUS[0]}" -eq 0 ] || failed=1
  result="$(grep -E '^[0-9]+ passed, [0-9]+ failed$' "$log")"
  if [ -z "$result" ]; then
    failed=1 result="stopped before its end"
    step="$(awk 'before == "" && $0 != "" { step = $0 } { before = $0 } END { print step }' "$log")"
    end="$(tail -n 12 "$log" | sed -E 's/(sif_secret_|eyJ|Bearer )[^" ]*|made-up-[a-z-]*-for-the-pod-tests/(hidden)/g' | tail -c 1100)"
    mark error "$test stopped before its end. Last step: ${step:0:200}"$'\n'"$end"
  fi
  summary+="$test: $result; $(grep '^at rest' "$log" | sed 's/$/; /')"
done
size="$(docker image inspect -f '{{.Size}}' "$1" | awk '{ printf "%.1f MB", $1 / 1000000 }')"
mark notice "${summary}image: ${size:-not there}"
exit $failed
