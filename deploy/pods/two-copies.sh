#!/usr/bin/env bash
# Proves that two copies of the finished image work as one server. README.md says how to run it.
source "$(dirname "$0")/common.sh"
settings+=(-e INTERFACES_UPLOAD_CONCURRENCY=2) # so that one stuck upload shows
run_tests two-copies.mjs
