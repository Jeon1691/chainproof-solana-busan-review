# Three-minute demo walkthrough

[Watch the recorded demo (2:59)](https://youtu.be/-cyzyfQ6Pdw).

1. Check the data source shown on the opening screen. Move to the point just after the project receives 20,000 TEST-USD and pays 12,000 to the installation vendor. The vault holds 8,000 TEST-USD, and the installation line shows the payment against its limit.
2. In Issuance, open the rejected 1,200-unit request, the approved 1,000-unit issuance, and the rejected reuse of that approval. Issuance units are reported separately from TEST-USD payouts.
3. Open the 3,000 TEST-USD metering payment while it is confirmed but not yet finalized. Advance to finalization: settled payouts total 15,000, the vault holds 5,000, and the remaining metering limit is zero. Open the rejected additional 500 TEST-USD request and confirm the settled totals remain unchanged.
4. Open the approval ID, invoice document hash, instruction position, and raw transaction JSON for the payment. Pin the slot and download `evidence.json` and `review.csv`.
5. Sign into the Operations Console with the test organization accounts. The requester and approver connect their own test wallets. Review a payout waiting for execution, cancellation by the auditor, and denial of cross-organization access.

For the vault-control comparison, replay the [Localnet capture](../demo/fixtures/vault-comparison-localnet.json). Under the same test signer, amount, and destination, the single-owner vault went from 20,000 to zero; the PDA-owned vault rejected the transfer and kept its 20,000 balance. This comparison was run on Localnet, not Devnet.
