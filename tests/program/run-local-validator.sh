#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
root="$(pwd)"
ledger="$(mktemp -d "${TMPDIR:-/tmp}/chainproof-validator.XXXXXX")"
rpc_port="${CHAINPROOF_TEST_RPC_PORT:-18899}"
[[ "$rpc_port" =~ ^[1-9][0-9]{3,4}$ && "$rpc_port" -le 65000 ]]
faucet_port=$((rpc_port + 2))
gossip_port=$((rpc_port + 3))
export SOLANA_LOCAL_RPC="http://127.0.0.1:${rpc_port}"
solana-test-validator --ledger "$ledger" --bind-address 127.0.0.1 --rpc-port "$rpc_port" --faucet-port "$faucet_port" --gossip-port "$gossip_port" \
  --bpf-program 4oi131hax2xQt7scxER246reP4rrGHCwAh42w5oWV4mJ "$root/target/deploy/rwa_control.so" >"$ledger/validator.log" 2>&1 &
validator_pid=$!
cleanup() {
  kill "$validator_pid" 2>/dev/null || true
  wait "$validator_pid" 2>/dev/null || true
}
trap cleanup EXIT
for attempt in $(seq 1 60); do
  if ! kill -0 "$validator_pid" 2>/dev/null; then
    cat "$ledger/validator.log" >&2
    exit 1
  fi
  if curl --silent --fail --max-time 1 -H 'Content-Type: application/json' \
    -d '{"jsonrpc":"2.0","id":1,"method":"getHealth"}' "$SOLANA_LOCAL_RPC" | grep -q '"result":"ok"'; then
    corepack pnpm --dir tests/program test:validator
    exit
  fi
  sleep 1
done
cat "$ledger/validator.log" >&2
exit 1
