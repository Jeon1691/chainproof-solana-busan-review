# ChainProof for Solana RWA

**Busan Blockchain Hackathon 2026 | Secure the Chain | Solana Devnet**

ChainProof helps an RWA issuer enforce spending rules before funds move and gives an auditor evidence to reconcile approvals with finalized transactions. The demo uses a fictional energy-efficiency retrofit at a Busan logistics center. All assets and business data in the demo are for testing.

[Watch the 2:59 demo](https://youtu.be/-cyzyfQ6Pdw) · [Demo walkthrough](docs/demo.md) · [Verification notes](docs/verification.md) · [Self-assessment](docs/judge-audit.txt)

## What the demo shows

| Scenario | What to review |
| --- | --- |
| Approved installation payment: **12,000 TEST-USD** | [Finalized Devnet transaction](https://explorer.solana.com/tx/3nrKpyNLNxGdQ4eziMnFebrMYBkQ3csp3CDg4GuYYERHodqJsMHepPYEuyCgPpayJnbfm7pAi6J9nCJFyZxHvVG9?cluster=devnet) |
| Additional payment request: **500 TEST-USD** above the remaining limit | [Rejected Devnet transaction](https://explorer.solana.com/tx/5ovGN8z6ekaxMsStQfEUAPLSwD5RpouTQQe1kNGtM4zHpLKpGdicR2S4kkYi3otjRQJPTkdbYXxHsNJZZwE1zDDY?cluster=devnet) |
| Program upgrade authority moved to a **Squads v4 vault** with **2-of-3 approval and a 24-hour timelock** | [Governance evidence](demo/fixtures/devnet-governance.json) |

Follow a payment from request and independent approval to execution and reconciliation. The Anchor program enforces issuance and payout rules on-chain. A Rust indexer captures RPC records, tracks confirmation and finality, and maintains a PostgreSQL ledger. The UI connects approvals, invoices, and transactions and provides JSON and CSV evidence exports. The recorded demo is the quickest way to review the flow without running a node or connecting a wallet.

This repository is a review snapshot of selected files from the approved demo deployment commit `79649e08b42aa0d8f585c3b3cf67e21260aa09d1`. It contains no private development history, production secrets, or real wallet keys.

## Run the local demo

Prerequisites: Docker Compose, Python 3, Node.js 22.23.2 with Corepack, and Rust 1.99.0. The monitoring UI can run on the bundled replay data.

```sh
python3 deploy/scripts/prepare-demo.py
docker compose -f deploy/compose.yaml -f deploy/compose.local.yaml up -d --build --wait
docker compose -f deploy/compose.yaml -f deploy/compose.local.yaml exec -T postgres \
  psql -v ON_ERROR_STOP=1 -U postgres -d chainproof < .deploy-secrets/identity.sql
```

Open [Monitoring](http://localhost:3000) or the [Operations Console](http://localhost:3000/operations). The timeline covers the confirmed installation payment, the metering payment before and after finalization, and the rejected additional payment. The bundled replay is a synthetic scenario. A separate [Localnet RPC capture](demo/fixtures/busan-localnet-rpc.json) contains results from a local validator.

The setup script generates organization-specific test credentials in `.deploy-secrets/demo-accounts.json`. The `requester`, `approver`, `executor`, and `auditor` accounts have distinct roles. The `admin` and `review-admin` accounts request and approve permission changes, respectively. Keep all generated credentials and keys local. The local Compose override binds the web, API, Keycloak, and PostgreSQL ports to loopback.

For the identity smoke test, install Playwright Chromium and run `node deploy/scripts/oidc-smoke.mjs`. Set `PLAYWRIGHT_CHANNEL=chrome` to use your installed Chrome instead.

## Reproduce transactions on Localnet

The `programs/rwa-control` program targets Anchor 0.32.1. The local validator uses Agave 2.3.13. See the [verification notes](docs/verification.md) for the full test and code-generation commands.

```sh
corepack pnpm install --frozen-lockfile
cargo build-sbf --tools-version v1.57 -- --locked
corepack pnpm --filter @chainproof/program-tests test
bash tests/program/run-local-validator.sh
bash deploy/scripts/fuzz-ci.sh 50
```

To capture a new replay, start a dedicated local validator:

```sh
solana-test-validator --bind-address 127.0.0.1 --rpc-port 18899 \
  --ledger /tmp/chainproof-local-ledger \
  --bpf-program 4oi131hax2xQt7scxER246reP4rrGHCwAh42w5oWV4mJ target/deploy/rwa_control.so
```

Then run the capture and verification in another terminal:

```sh
corepack pnpm --filter @chainproof/demo capture local-output
cargo +1.99.0 run --manifest-path apps/indexer/Cargo.toml --locked -- \
  replay-check demo/local-output/replay.json
```

The capture writes setup and reconciliation metadata to `live.json` and RPC observations to `replay.json`. Use `--setup-only` to prepare the project and invoices without executing the payments. Use disposable test wallets; never commit generated keypairs or RPC credentials.

For Devnet, the capture tool expects `CHAINPROOF_CAPTURE_CLUSTER=devnet`, `SOLANA_RPC_URL`, and `CHAINPROOF_CAPTURE_PAYER`. It checks the network genesis hash and the deployed program before proceeding. Payments wait 150 slots after approval.

## Security boundaries

- **Enforced on-chain:** issuance amount and one-time approval use, approval expiry, fixed payout destinations, spending limits, separation of requester and approver, and cancellation by an authorized approver or auditor during the waiting period.
- **Monitored:** rejected requests, pending execution, role changes, program-upgrade activity, unmatched payouts, and gaps in RPC collection. The UI distinguishes a preflight check from a recorded on-chain rejection.
- **Trusted:** the independence of authorized signers, the Squads program, Devnet finality and RPC observations, off-chain invoice validation, and the initial allowlist and limits. An on-chain transfer does not establish a bank payment, an equipment installation, or energy savings.

The program remains upgradeable under the vault policy. These are prototype results from Devnet and a project self-assessment, not a third-party audit or production security assurance.
