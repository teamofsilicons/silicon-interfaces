#!/usr/bin/env bash
# All backend tests against a finished image: deploy/pods/test.sh IMAGE
# It ends with 0 only if every test passed. The deploy workflow runs it before anything goes live.
cd "$(dirname "$0")" || exit 1
[ $# -eq 1 ] || { echo "Say which image to test: $0 IMAGE"; exit 2; }
failed=0
for test in two-copies backend-test; do
  echo "== $test"
  "./$test.sh" "$1" || failed=1
done
exit $failed
