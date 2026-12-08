# Verification and security self-assessment

## Verification commands

```sh
SQLX_OFFLINE=true cargo +1.99.0 clippy --manifest-path apps/indexer/Cargo.toml --locked --all-targets -- -D warnings
SQLX_OFFLINE=true cargo +1.99.0 test --manifest-path apps/indexer/Cargo.toml --locked
bash deploy/scripts/generate-web-contract.sh --check
corepack pnpm --filter @chainproof/web typecheck
corepack pnpm --filter @chainproof/web test
```

For PostgreSQL integration tests, point `CHAINPROOF_TEST_DATABASE_URL` and `CHAINPROOF_LEDGER_TEST_DATABASE_URL` at dedicated test databases. From `apps/indexer`, run `SQLX_OFFLINE=false cargo sqlx prepare --check -- --all-targets --locked` against a migrated test database to verify SQLx metadata.

## Browser and Localnet coverage

The original project's CI runs the `web` and `oidc` jobs on PRs and main as part of the `gate` check. It uses a production Next.js build and dedicated PostgreSQL. The Localnet job starts two Keycloak realms and a real Solana test validator and generates disposable accounts and keys for each run. GitHub Actions are disabled in this public review snapshot.

| Area | What was checked |
| --- | --- |
| Monitoring and flows | Aggregates and line-item limits, chart time range, flow filters, raw transactions from alerts, loading, errors, retries, empty states, and mobile layouts. |
| Issuance, alerts, and audit replay | Timeline controls, unchanged totals after rejection, approval and rejection details, JSON and CSV downloads, and Localnet vault-comparison evidence. |
| Live updates | SSE reconnection and refreshed snapshots, switch to replay when collection is delayed, visual flow cues, pause, and reduced motion. |
| Reviewer sandbox | Isolation across browser sessions, successful payout, waiting period, rejection at the line-item limit, auditor cancellation, reset, and access to evidence. |
| Console security and evidence | Per-response script nonce, blocked unauthorized inline scripts, browser permissions policy, distinct signers in approval records, unchanged heartbeat, one request for finalized transaction evidence, and mobile detail views. |
| Multisig setup | Squads configuration, signer validation, wallet rejection, wallet and disposable-key signing, comparison with the finalized account, and signature lookup after RPC throttling. |
| Identity and wallets | Two Keycloak realms, cookies and logout, cross-organization access denial for reads, evidence, SSE and audit, CSRF, SIWS nonce reuse rejection, test key files, and Wallet Standard integration. |
| Organization administration | Separate administrators, teams, membership, project assignment, grants and revocation, effective permissions and audit history, project-scoped tokens, deduplication, and auditor alert review. |
| Localnet transactions | Request, approval, and execution by separate accounts; finalized issuance and payout receipts; invoice reconciliation; cancellation and denied re-execution; and rejection of a previous key after on-chain role rotation. |

The `console` suite uses a test API and stored replay data. Error, SSE reconnection, wallet adapter, and revoked-role UI states use controlled responses. The multisig browser tests check real disposable-key signatures and Squads transaction encoding with mocked Devnet RPC responses. The `localnet` suite uses real Keycloak, PostgreSQL, and a local Solana validator. Rust integration tests, Anchor tests, and Trident separately check ledger and on-chain invariants.

- Run `corepack pnpm --filter @chainproof/web test` for the console suite. The default test API is `127.0.0.1:8080`.
- Run `CHAINPROOF_OPERATOR_SMOKE=1 bash deploy/scripts/smoke-local-identity.sh` for Localnet. It requires the CI-style SBF, indexer, and production Next.js builds. Missing fixtures or identity environment variables cause the project to fail rather than silently skip.
- The original CI archives JUnit output under `playwright-console` and `playwright-localnet`. For Localnet tests involving logins and keys, browser traces, screenshots, and video recording are disabled.

## Reviewed invariants

| Layer | Verification focus |
| --- | --- |
| Anchor and SPL Token | Expected PDA derivation and owners, relevant wallet signatures, separate mint and vault authorities, distinct mints and decimals, fixed payout destinations, atomic issuance and payout, and rejection of approval reuse and self-approval. |
| Trident | Regression coverage for account substitution, approval reuse, signer constraints, limits, token balances, and usage accounting. |
| Ledger | Failed instructions stay out of finalized totals. Duplicate receipts, competing cursors, repeated finality lookups, and restarts do not double-count a payout. Raw RPC and invoice revisions are retained. |
| Organization API | Organization and project authorization; protected SSE rechecks the session and current permissions after connection. Tests cover CSRF origin and token checks, one-time SIWS, credential revocation, and denial of cross-organization access. |
| Deployment | The original deployment promoted two verified images by digest. The initial SSE event was checked through same-origin proxies in local and public environments. |

Review fixes covered issuance quantities per approval, separation of approval processing from execution, organization-specific CLI scopes, initial replay selection for replay-only deployments, and Keycloak profile initialization. Deployment evidence records the URL, program ID, and transaction signatures used at verification time.

## Recorded local results

- Three LiteSVM tests, issuance, payout, role rotation and concurrent execution checks on `solana-test-validator`, and 1,000 Trident runs passed. The regenerated Anchor IDL matched the checked-in IDL byte for byte.
- The [Localnet RPC capture](../demo/fixtures/busan-localnet-rpc.json) records the 20,000 deposit, 12,000 installation payout, 3,000 metering payout from confirmed to finalized, and the rejected additional 500. The rejected request left settled payouts at 15,000 and the vault balance at 5,000.
- Browser tests verified both Keycloak realms, organization read boundaries, and session invalidation on logout. In a separate browser operator test, the request and approval from different accounts finalized against the same issuance approval PDA.
- An independent executor's installation payment finalized at Localnet slot 2205. The vault moved from 20,000 to 8,000, the recipient from zero to 12,000, and the ledger matched invoice version 1 and all three finalized receipts.
- After restoring that test environment into a fresh PostgreSQL database, the raw reconciled amount (1,200,000), four ledger events, three alerts, three successful receipts, and all four source signatures and finalized slots matched the original.

See the [Devnet self-assessment](judge-audit.txt) for production-independent Devnet evidence and remaining trust assumptions.
