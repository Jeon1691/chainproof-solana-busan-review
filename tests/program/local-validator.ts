import assert from 'node:assert/strict';
import { setTimeout as pause } from 'node:timers/promises';
import { ComputeBudgetProgram, Connection, Keypair, Transaction } from '@solana/web3.js';
import { setup, verifyLifecycle, type TestRuntime } from './scenario.js';

const endpoint = process.env.ANCHOR_PROVIDER_URL ?? process.env.SOLANA_LOCAL_RPC ?? 'http://127.0.0.1:18899';
assert.ok(['localhost', '127.0.0.1', '[::1]'].includes(new URL(endpoint).hostname), 'A loopback validator is required');
const connection = new Connection(endpoint, 'confirmed');
const payer = Keypair.generate();
let nonce = 0;
async function confirmed(signature: string) {
  for (let attempt = 0; attempt < 120; attempt++) {
    const { value: [status] } = await connection.getSignatureStatuses([signature]);
    if (status?.confirmationStatus === 'confirmed' || status?.confirmationStatus === 'finalized') {
      return status.err;
    }
    await pause(250);
  }
  throw new Error(`Validator did not confirm transaction ${signature}`);
}
const runtime: TestRuntime = {
  payer,
  async fund(keys) {
    for (const key of keys) {
      const signature = await connection.requestAirdrop(key.publicKey, 1_000_000_000);
      assert.equal(await confirmed(signature), null);
    }
  },
  rent: space => connection.getMinimumBalanceForRentExemption(space),
  async slot() { return BigInt(await connection.getSlot()); },
  async reachSlot(slot) {
    for (let attempt = 0; attempt < 240; attempt++) {
      if (BigInt(await connection.getSlot()) >= slot) return;
      await pause(250);
    }
    throw new Error(`Validator did not reach slot ${slot}`);
  },
  async data(key) { return (await connection.getAccountInfo(key))?.data ?? null; },
  async send(instructions, signers) {
    const latest = await connection.getLatestBlockhash();
    const tx = new Transaction({ feePayer: payer.publicKey, blockhash: latest.blockhash, lastValidBlockHeight: latest.lastValidBlockHeight });
    tx.add(ComputeBudgetProgram.setComputeUnitPrice({ microLamports: ++nonce }), ...instructions);
    tx.sign(payer, ...signers);
    const signature = await connection.sendRawTransaction(tx.serialize(), { skipPreflight: true });
    const error = await confirmed(signature);
    for (let attempt = 0; attempt < 20; attempt++) {
      const landed = await connection.getTransaction(signature, { commitment: 'confirmed', maxSupportedTransactionVersion: 0 });
      if (landed) return { error, logs: landed.meta?.logMessages ?? [] };
      await pause(100);
    }
    throw new Error(`Validator did not return recorded transaction ${signature}`);
  },
};

await verifyLifecycle(runtime);
const f = await setup(runtime, { projectCap: 1_000n, installationCap: 500n, meteringCap: 500n, funding: 1_000n });
const first = await f.readyPayment('concurrent-a', 0, 400n, f.installationKey);
const second = await f.readyPayment('concurrent-b', 0, 400n, f.installationKey);
await runtime.reachSlot(second.executeAfter);
const results = await Promise.all([first, second].map(({ key }) => runtime.send([f.pay(key, 400n, f.installationKey)], [f.executor])));
assert.equal(results.filter(result => result.error === null).length, 1);
assert.ok(results.some(result => result.logs.some(line => line.includes('CategoryCapExceeded'))), JSON.stringify(results));
assert.equal((await f.projectState()).categories[0].used, 400n);
assert.equal(await f.tokenAmount(f.vaultKey), 600n);
console.log('Local validator verified issuance and mint decoding, distinct approvals, payment limits, role rotation, and concurrent cap contention.');
