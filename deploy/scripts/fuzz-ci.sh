#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../trident-tests"
export TRIDENT_ITERATIONS="${1:?expected Trident iteration count}"
[[ "$TRIDENT_ITERATIONS" =~ ^[1-9][0-9]*$ ]]
cargo +1.99.0 run --locked --bin fuzz_0
