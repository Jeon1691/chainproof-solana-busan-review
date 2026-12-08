#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
secret_dir=${CHAINPROOF_SECRET_DIR:-"$PWD/.deploy-secrets"}
if [[ ! -d "$secret_dir" ]]; then
  deploy/scripts/prepare-demo.py --directory "$secret_dir"
fi
export CHAINPROOF_SECRET_DIR="$secret_dir"
compose=(docker compose -p "${CHAINPROOF_SMOKE_COMPOSE_PROJECT:-chainproof}" -f deploy/compose.yaml -f deploy/compose.local.yaml)
"${compose[@]}" up -d --wait postgres keycloak
curl --silent --fail --retry 30 --retry-delay 2 --retry-all-errors --max-time 10 \
  http://localhost:8180/realms/chainproof-demo/.well-known/openid-configuration > /dev/null
runtime=$(cat "$secret_dir/db_runtime_url")
owner=$(cat "$secret_dir/db_migration_url")
export DATABASE_URL="${runtime/@postgres\//@127.0.0.1:15432/}"
export DATABASE_MIGRATION_URL="${owner/@postgres\//@127.0.0.1:15432/}"
export CHAINPROOF_ORIGIN=http://localhost:3000
export CHAINPROOF_DEMO_CREDENTIALS="$secret_dir/demo-accounts.json"
indexer=${CHAINPROOF_INDEXER_BIN:-apps/indexer/target/debug/chainproof-indexer}
logs=$(mktemp -d)
indexer_pid=""
web_pid=""
validator_pid=""
cleanup() {
  for pid in "$indexer_pid" "$web_pid" "$validator_pid"; do
    if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; fi
  done
}
trap cleanup EXIT
if [[ "${CHAINPROOF_OPERATOR_SMOKE:-0}" == 1 ]]; then
  export SOLANA_RPC_URL=http://127.0.0.1:18899
  if curl --silent --max-time 2 --output /dev/null "$SOLANA_RPC_URL"; then
    printf '%s\n' 'Localnet Playwright requires an unused RPC port 18899.' >&2
    exit 1
  fi
  solana-test-validator --ledger "$logs/validator" --bind-address 127.0.0.1 --rpc-port 18899 \
    --faucet-port 18901 --gossip-port 18902 --limit-ledger-size 2000000 \
    --bpf-program 4oi131hax2xQt7scxER246reP4rrGHCwAh42w5oWV4mJ "$PWD/target/deploy/rwa_control.so" \
    > "$logs/validator.log" 2>&1 &
  validator_pid=$!
  curl --silent --fail --retry 30 --retry-delay 1 --retry-all-errors --max-time 5 -H 'Content-Type: application/json' \
    -d '{"jsonrpc":"2.0","id":1,"method":"getHealth"}' "$SOLANA_RPC_URL" | jq -e '.result == "ok"'
  kill -0 "$validator_pid"
  CHAINPROOF_CAPTURE_LOCALNET_DELAY_SLOTS=64 corepack pnpm --filter @chainproof/demo capture "$logs/operator" --setup-only
  export CHAINPROOF_LIVE_CONFIG="$logs/operator/live.json"
  export CHAINPROOF_REPLAY_FIXTURE="$logs/operator/replay.json"
  export CHAINPROOF_CAPTURE_DIR="$logs/operator"
  export CHAINPROOF_PAYMENT_SETUP_DIR="$logs/operator"
fi
"$indexer" > "$logs/indexer.log" 2>&1 &
indexer_pid=$!
curl --silent --fail --retry 30 --retry-delay 1 --retry-connrefused http://localhost:8080/readyz
"${compose[@]}" exec -T postgres psql -v ON_ERROR_STOP=1 -U postgres -d chainproof < "$secret_dir/identity.sql" > "$logs/identity.log"
standalone=apps/web/.next/standalone/apps/web
mkdir -p "$standalone/.next"
cp -R apps/web/.next/static "$standalone/.next/"
cp -R apps/web/public "$standalone/"
HOSTNAME=127.0.0.1 PORT=3000 CHAINPROOF_API_ORIGIN=http://127.0.0.1:8080 \
  node "$standalone/server.js" > "$logs/web.log" 2>&1 &
web_pid=$!
curl --silent --fail --retry 30 --retry-delay 1 --retry-connrefused http://localhost:3000/api/projects/busan-demo/snapshot > /dev/null
if [[ "${CHAINPROOF_OPERATOR_SMOKE:-0}" == 1 ]]; then
  CHAINPROOF_WEB_TEST_URL="$CHAINPROOF_ORIGIN" corepack pnpm --filter @chainproof/web test:localnet
else
  node deploy/scripts/oidc-smoke.mjs
fi
