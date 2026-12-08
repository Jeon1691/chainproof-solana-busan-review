#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
if [[ -z "${CHAINPROOF_INDEXER_BIN:-}" ]]; then
  cargo +1.99.0 run --quiet --manifest-path apps/indexer/Cargo.toml --locked -- openapi > "$temp/openapi.json"
else
  "$CHAINPROOF_INDEXER_BIN" openapi > "$temp/openapi.json"
fi
corepack pnpm exec openapi-typescript "$temp/openapi.json" -o "$temp/api.generated.ts"
out=apps/web/lib/api.generated.ts
if [[ "${1:-}" == --check ]]; then
  diff -u "$out" "$temp/api.generated.ts"
else
  mkdir -p "$(dirname "$out")"
  cp "$temp/api.generated.ts" "$out"
fi
