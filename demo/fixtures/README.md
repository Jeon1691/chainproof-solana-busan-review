# Replay fixtures

`busan-logistics.json` contains synthetic Solana JSON-RPC responses. Its signatures and accounts were constructed for local verification. The API exposes `mode: replay` and `provenance: synthetic` for this dataset.

The five recorded observation steps cover a 20,000 TEST-USD deposit, a rejected 1,200-unit issuance, an accepted 1,000-unit issuance, a rejected approval reuse, a finalized 12,000 installation payment, a 3,000 metering payment progressing from confirmed to finalized, and a rejected 500 metering overage. The funded vault ends at 5,000 TEST-USD.

Run `cargo run --manifest-path apps/indexer/Cargo.toml --locked -- replay-check` to decode the raw responses and print the snapshots for each step.

A captured RPC fixture uses the same envelope. Provide the actual project configuration and invoice versions, set the provenance to `devnet_rpc` or `localnet_rpc`, and preserve each raw `getTransaction` response as the string in `responseBody`. Write the commitment used in each request as `finality` and the observation timestamp as `observedAt`. Each step records its verified range and observation order. Import a fixture with `import-replay PATH` or set `CHAINPROOF_REPLAY_FIXTURE` at service startup. Retrieve the stored fixture with `export-replay PROJECT SCENARIO`.

`busan-localnet-rpc.json` preserves 19 `getTransaction` response bodies from a local Solana test validator on November 24, 2026. It includes the confirmed and finalized observations of the same metering transfer. Use `cargo run --manifest-path apps/indexer/Cargo.toml --locked -- replay-check demo/fixtures/busan-localnet-rpc.json` to reproduce all five frames. Its test signatures refer to the local validator ledger.

`busan-devnet-rpc.json` is a finalized Solana Devnet capture with a confirmed metering observation, the finalized original responses, and the auditor cancellation. `busan-devnet-live.json` contains the corresponding public account configuration and invoice hashes. `devnet-program.json` records the separately verified deployment and the authority state. The deployment record reflects the authority before the transfer. The later finalized record, [`devnet-governance.json`](devnet-governance.json), shows the transfer to a Squads v4 vault with 2-of-3 approval and a 24-hour timelock.
