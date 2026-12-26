#!/usr/bin/env bash
# Every address of the server, over HTTP, with the finished image; and move-data with made-up files.
source "$(dirname "$0")/common.sh"
settings+=(-e INTERFACES_UPLOAD_QUOTA_BYTES=1073741824) # 1 GiB, so that the test can fill it
run_tests backend.mjs
