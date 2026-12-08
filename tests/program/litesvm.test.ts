import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { FailedTransactionMetadata, LiteSVM } from 'litesvm';
import { ComputeBudgetProgram, Keypair, Transaction, type TransactionInstruction } from '@solana/web3.js';
import { ApprovalStatus } from '@chainproof/clients';
import { address, getTransactionDecoder, lamports } from '@solana/kit';
import { mustFail, mustSucceed, programId, setup, verifyLifecycle, type TestRuntime } from './scenario.js';

function runtime(): TestRuntime {
  const vm = new LiteSVM();
  vm.addProgramFromFile(address(programId.toBase58()), fileURLToPath(new URL('../../target/deploy/rwa_control.so', import.meta.url)));
  const payer = Keypair.generate();
  let nonce = 0;
  return {
    payer,
    async fund(keys) { for (const key of keys) vm.airdrop(address(key.publicKey.toBase58()), lamports(1_000_000_000n)); },
    async rent(space) { return Number(vm.minimumBalanceForRentExemption(BigInt(space))); },
    async slot() { return vm.getClock().slot; },
    async reachSlot(slot) { if (vm.getClock().slot < slot) vm.warpToSlot(slot); },
    async data(key) {
      const account = vm.getAccount(address(key.toBase58()));
      return account.exists ? Uint8Array.from(account.data) : null;
    },
    async send(instructions, signers) {
      const transaction = new Transaction({ feePayer: payer.publicKey, recentBlockhash: vm.latestBlockhash() });
      transaction.add(ComputeBudgetProgram.setComputeUnitPrice({ microLamports: ++nonce }), ...instructions);
      transaction.sign(payer, ...signers);
      const result = vm.sendTransaction(getTransactionDecoder().decode(transaction.serialize()));
      return result instanceof FailedTransactionMetadata
        ? { error: result.err().toString(), logs: result.meta().logs() }
        : { error: null, logs: result.logs() };
    },
  };
}

function removeSigner(instruction: TransactionInstruction, index: number) {
  const key = instruction.keys[index];
  instruction.keys[index] = { ...key, isSigner: false };
  return instruction;
}

test('exact issuance, immutable spending policy, caps, and dual role rotation', async () => {
  await verifyLifecycle(runtime());
});

test('delay, expiry, cancellation, missing signatures, and unchanged balances', async () => {
  const vm = runtime();
  const f = await setup(vm);
  const invoice = await f.readyPayment('cancel', 1, 10_000n, f.meteringKey);
  await mustFail(vm, 'ExecutionDelay', [f.pay(invoice.key, 10_000n, f.meteringKey)], f.executor);
  await mustFail(vm, /AccountNotSigner|ConstraintSigner/, [removeSigner(f.cancelPay(invoice.key, f.auditor), 2)]);
  await mustFail(vm, 'Unauthorized', [f.cancelPay(invoice.key, f.requester)], f.requester);
  await mustSucceed(vm, [f.cancelPay(invoice.key, f.auditor)], f.auditor);
  await vm.reachSlot(invoice.executeAfter);
  await mustFail(vm, 'ApprovalCancelled', [f.pay(invoice.key, 10_000n, f.meteringKey)], f.executor);
  const cancelled = await f.payApproval(invoice.key);
  assert.equal(cancelled.body.status, ApprovalStatus.Cancelled);
  assert.equal(cancelled.cancellationReasonCode, 1);
  assert.equal(cancelled.cancelledBy, f.auditor.publicKey.toBase58());
  const tooEarly = await f.proposeIssue('short-expiry', (await vm.slot()) + 1n);
  await mustFail(vm, 'ApprovalExpired', [tooEarly.ix], f.requester);
  assert.equal(await vm.data(tooEarly.key), null);
  const expiry = (await vm.slot()) + 2n;
  const unsigned = await f.proposeIssue('expires', expiry);
  await mustFail(vm, /AccountNotSigner|ConstraintSigner|signature/i, [removeSigner(unsigned.ix, 2)]);
  const issuing = await f.proposeIssue('expires', expiry);
  await mustSucceed(vm, [issuing.ix], f.requester);
  await f.nextSlot();
  await mustSucceed(vm, [f.approveIssue(issuing.key)], f.approver);
  await vm.reachSlot(expiry);
  await mustFail(vm, 'ApprovalExpired', [f.issue(issuing.key, 1_000n)], f.requester);
  const payment = await f.readyPayment('expires-payment', 1, 10_000n, f.meteringKey);
  await vm.reachSlot((await f.payApproval(payment.key)).body.expiresAtSlot);
  await mustFail(vm, 'ApprovalExpired', [f.pay(payment.key, 10_000n, f.meteringKey)], f.executor);
  assert.equal(await f.tokenAmount(f.vaultKey), 2_000_000n);
  assert.equal(await f.tokenAmount(f.rwaRecipientKey.publicKey), 0n);
  assert.equal((await f.projectState()).projectUsed, 0n);
});

test('project cap and vault balance are independent gates', async () => {
  const vm = runtime();
  const f = await setup(vm, { projectCap: 900n, installationCap: 800n, meteringCap: 800n, funding: 1_000n });
  const initial = await f.readyPayment('install', 0, 600n, f.installationKey);
  const budget = await f.readyPayment('budget', 1, 301n, f.meteringKey);
  await vm.reachSlot(budget.executeAfter);
  await mustSucceed(vm, [f.pay(initial.key, 600n, f.installationKey)], f.executor);
  await mustFail(vm, 'ProjectCapExceeded', [f.pay(budget.key, 301n, f.meteringKey)], f.executor);
  assert.equal(await f.tokenAmount(f.vaultKey), 400n);
  assert.equal((await f.projectState()).projectUsed, 600n);

  const poor = await setup(vm, { projectCap: 900n, installationCap: 800n, meteringCap: 800n, funding: 10n });
  const invoice = await poor.readyPayment('balance', 0, 11n, poor.installationKey);
  await vm.reachSlot(invoice.executeAfter);
  await mustFail(vm, 'InsufficientVaultBalance', [poor.pay(invoice.key, 11n, poor.installationKey)], poor.executor);
  assert.equal((await poor.payApproval(invoice.key)).body.status, ApprovalStatus.Approved);
  assert.equal(await poor.tokenAmount(poor.vaultKey), 10n);
});
