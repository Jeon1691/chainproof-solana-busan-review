import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { getInitializeProjectInstruction, RWA_CONTROL_PROGRAM_ADDRESS } from '@chainproof/clients';
import { address, createNoopSigner, isSignerRole, isWritableRole } from '@solana/kit';
import {
  ACCOUNT_SIZE, createInitializeAccountInstruction, createInitializeMintInstruction,
  createMintToCheckedInstruction, createTransferCheckedInstruction, MINT_SIZE, TOKEN_PROGRAM_ID,
} from '@solana/spl-token';
import { Connection, Keypair, PublicKey, SystemProgram, Transaction, TransactionInstruction } from '@solana/web3.js';

const rpcUrl = 'http://127.0.0.1:18899';
const finality = 'finalized';
const connection = new Connection(rpcUrl, 'confirmed');
const program = new PublicKey(RWA_CONTROL_PROGRAM_ADDRESS);
const output = process.argv[2] ? resolve(process.argv[2]) : new URL('../fixtures/vault-comparison-localnet.json', import.meta.url);
const [genesisHash, programAccount, mintRent, tokenRent] = await Promise.all([
  connection.getGenesisHash(), connection.getAccountInfo(program),
  connection.getMinimumBalanceForRentExemption(MINT_SIZE), connection.getMinimumBalanceForRentExemption(ACCOUNT_SIZE),
]);
assert.ok(programAccount?.executable, 'Run a loopback test validator with the ChainProof program loaded.');

const signer = Keypair.generate();
const paymentMint = Keypair.generate();
const rwaMint = Keypair.generate();
const singleOwnerVault = Keypair.generate();
const recipient = Keypair.generate();
const meteringRecipient = Keypair.generate();
const recipientAuthority = Keypair.generate().publicKey;
const [approver, executor, auditor] = Array.from({ length: 3 }, () => address(Keypair.generate().publicKey.toBase58()));
const projectId = randomBytes(32);
const [project] = PublicKey.findProgramAddressSync([Buffer.from('project'), signer.publicKey.toBuffer(), projectId], program);
const derive = (seed: string) => PublicKey.findProgramAddressSync([Buffer.from(seed), project.toBuffer()], program)[0];
const vault = derive('vault');
const vaultAuthority = derive('vault_authority');
const mintAuthority = derive('mint_authority');
const decimals = 2;
const amount = 2_000_000n;
const ownerMismatch = { InstructionError: [0, { Custom: 4 }] };

async function send(instructions: TransactionInstruction[], additionalSigners: Keypair[] = [], commitment: 'confirmed' | 'finalized' = finality, expectedError: unknown = null) {
  const latest = await connection.getLatestBlockhash();
  const transaction = new Transaction({ feePayer: signer.publicKey, blockhash: latest.blockhash, lastValidBlockHeight: latest.lastValidBlockHeight });
  transaction.add(...instructions);
  transaction.sign(signer, ...additionalSigners);
  // Submit the expected rejection to the validator so it has a finalized receipt.
  const signature = await connection.sendRawTransaction(transaction.serialize(), { skipPreflight: expectedError !== null });
  const result = await connection.confirmTransaction({ ...latest, signature }, commitment);
  assert.deepEqual(result.value.err, expectedError, signature);
  return signature;
}

async function observe<T>(method: string, params: unknown[]) {
  const request = { jsonrpc: '2.0', id: 1, method, params };
  const response = await fetch(rpcUrl, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(request), signal: AbortSignal.timeout(10_000),
  });
  assert.ok(response.ok, `${method} returned HTTP ${response.status}`);
  const responseBody = await response.text();
  const parsed = JSON.parse(responseBody) as { result?: T; error?: unknown };
  assert.equal(parsed.error, undefined, responseBody);
  assert.ok(parsed.result, `${method} returned an empty result`);
  return { result: parsed.result, evidence: { observedAt: new Date().toISOString(), request, responseBody } };
}

const rpcOptions = { encoding: 'jsonParsed', commitment: finality };
const trackedAccounts = [singleOwnerVault.publicKey, vault, recipient.publicKey];
const trackedAddresses = trackedAccounts.map(account => account.toBase58());
const trackedAuthorities = [signer.publicKey, vaultAuthority, recipientAuthority].map(key => key.toBase58());

type TokenAccount = { owner: string; data: { parsed: { info: { owner: string; mint: string; tokenAmount: { amount: string; decimals: number } } } } };
type TokenBalance = { accountIndex: number; mint: string; owner: string; uiTokenAmount: { amount: string; decimals: number } };
type Receipt = {
  slot: number;
  meta: { err: unknown; preTokenBalances: TokenBalance[]; postTokenBalances: TokenBalance[]; logMessages: string[] };
  transaction: {
    signatures: string[];
    message: {
      accountKeys: { pubkey: string; signer: boolean }[];
      instructions: { programId: string; parsed?: { type: string; info: unknown } }[];
    };
  };
};

async function snapshot(minContextSlot: number, expected: bigint[]) {
  const { result, evidence } = await observe<{ context: { slot: number }; value: (TokenAccount | null)[] }>(
    'getMultipleAccounts', [trackedAddresses, { ...rpcOptions, minContextSlot }],
  );
  assert.equal(result.value.length, trackedAccounts.length);
  assert.ok(result.context.slot >= minContextSlot);
  const amounts = result.value.map((account, index) => {
    assert.ok(account);
    assert.equal(account.owner, TOKEN_PROGRAM_ID.toBase58());
    const { owner, mint, tokenAmount } = account.data.parsed.info;
    assert.equal(owner, trackedAuthorities[index]);
    assert.equal(mint, paymentMint.publicKey.toBase58());
    assert.equal(tokenAmount.decimals, decimals);
    return tokenAmount.amount;
  });
  assert.deepEqual(amounts, expected.map(String));
  const [singleOwner, controlled, destination] = amounts;
  return { slot: result.context.slot, balances: { singleOwner, controlled, destination }, ...evidence };
}

async function record(signature: string) {
  const { result, evidence } = await observe<Receipt>('getTransaction', [signature, { ...rpcOptions, maxSupportedTransactionVersion: 0 }]);
  assert.equal(result.transaction.signatures[0], signature);
  return { signature, slot: result.slot, ...evidence, result };
}

async function compare(sourceIndex: 0 | 1, expectedError: unknown, sourceAfter: bigint, recipientBefore: bigint, recipientAfter: bigint) {
  const source = trackedAccounts[sourceIndex];
  const instruction = createTransferCheckedInstruction(source, paymentMint.publicKey, recipient.publicKey, signer.publicKey, amount, decimals);
  const { result, ...receipt } = await record(await send([instruction], [], finality, expectedError));
  assert.deepEqual(result.meta.err, expectedError);
  const { accountKeys, instructions } = result.transaction.message;
  assert.deepEqual(accountKeys.filter(key => key.signer).map(key => key.pubkey), [signer.publicKey.toBase58()]);
  assert.equal(instructions.length, 1);
  assert.equal(instructions[0].programId, TOKEN_PROGRAM_ID.toBase58());
  assert.deepEqual(instructions[0].parsed, { type: 'transferChecked', info: {
      authority: signer.publicKey.toBase58(), source: source.toBase58(), mint: paymentMint.publicKey.toBase58(),
      destination: recipient.publicKey.toBase58(),
      tokenAmount: { amount: String(amount), decimals, uiAmount: Number(amount) / 10 ** decimals, uiAmountString: '20000' },
  } });
  for (const [balances, expected] of [
    [result.meta.preTokenBalances, [amount, recipientBefore]],
    [result.meta.postTokenBalances, [sourceAfter, recipientAfter]],
  ] as const) {
    for (const [index, accountIndex] of [sourceIndex, 2].entries()) {
      const balanceIndex = accountKeys.findIndex(key => key.pubkey === trackedAddresses[accountIndex]);
      const balance = balances.find(item => item.accountIndex === balanceIndex);
      assert.ok(balance);
      assert.equal(balance.owner, trackedAuthorities[accountIndex]);
      assert.equal(balance.mint, paymentMint.publicKey.toBase58());
      assert.equal(balance.uiTokenAmount.decimals, decimals);
      assert.equal(balance.uiTokenAmount.amount, String(expected[index]));
    }
  }
  if (expectedError) assert.ok(result.meta.logMessages.some(line => line.includes('owner does not match')));
  return { ...receipt, error: result.meta.err, source: source.toBase58(), authority: trackedAuthorities[sourceIndex] };
}

const airdrop = await connection.requestAirdrop(signer.publicKey, 1_000_000_000);
assert.equal((await connection.confirmTransaction({ ...await connection.getLatestBlockhash(), signature: airdrop }, 'confirmed')).value.err, null);

const createAccount = (key: Keypair, space: number, lamports: number) => SystemProgram.createAccount({
  fromPubkey: signer.publicKey, newAccountPubkey: key.publicKey, space, lamports, programId: TOKEN_PROGRAM_ID,
});
const setupAccounts = await send([
  createAccount(paymentMint, MINT_SIZE, mintRent),
  createInitializeMintInstruction(paymentMint.publicKey, decimals, signer.publicKey, null),
  createAccount(rwaMint, MINT_SIZE, mintRent),
  createInitializeMintInstruction(rwaMint.publicKey, 0, mintAuthority, null),
  ...[singleOwnerVault, recipient, meteringRecipient].flatMap(account => [
    createAccount(account, ACCOUNT_SIZE, tokenRent),
    createInitializeAccountInstruction(account.publicKey, paymentMint.publicKey, account === singleOwnerVault ? signer.publicKey : recipientAuthority),
  ]),
], [paymentMint, rwaMint, singleOwnerVault, recipient, meteringRecipient], 'confirmed');

const addr = (key: PublicKey) => address(key.toBase58());
const initializeProject = getInitializeProjectInstruction({
  requester: createNoopSigner(addr(signer.publicKey)), project: addr(project), projectId,
  rwaMint: addr(rwaMint.publicKey), paymentMint: addr(paymentMint.publicKey), vault: addr(vault),
  mintAuthority: addr(mintAuthority), vaultAuthority: addr(vaultAuthority),
  installationRecipient: addr(recipient.publicKey), meteringRecipient: addr(meteringRecipient.publicKey),
  approver, executor, auditor, projectCap: amount, installationCap: amount, meteringCap: amount, delaySlots: 8n,
});
const initializeSignature = await send([new TransactionInstruction({
  programId: program, data: Buffer.from(initializeProject.data),
  keys: initializeProject.accounts.map(meta => ({ pubkey: new PublicKey(meta.address), isSigner: isSignerRole(meta.role), isWritable: isWritableRole(meta.role) })),
})], [], 'confirmed');

const funding = await send(trackedAccounts.slice(0, 2).map(account =>
  createMintToCheckedInstruction(paymentMint.publicKey, account, signer.publicKey, amount, decimals),
));
const setupSignatures = [setupAccounts, initializeSignature, funding];
const { result: setupStatus, evidence: setupEvidence } = await observe<{
  value: ({ slot: number; err: unknown; confirmationStatus: string } | null)[];
}>('getSignatureStatuses', [setupSignatures, { searchTransactionHistory: true }]);
assert.equal(setupStatus.value.length, setupSignatures.length);
const setupSlots = setupStatus.value.map(status => {
  assert.ok(status);
  assert.equal(status.confirmationStatus, finality);
  assert.equal(status.err, null);
  return status.slot;
});
const before = await snapshot(Math.max(...setupSlots), [amount, amount, 0n]);
const singleOwner = await compare(0, null, 0n, 0n, amount);
const afterOwner = await snapshot(singleOwner.slot, [0n, amount, amount]);
const controlled = await compare(1, ownerMismatch, amount, amount, amount);
const afterControlled = await snapshot(controlled.slot, [0n, amount, amount]);

const fixture = {
  schemaVersion: 1, cluster: 'localnet', provenance: 'localnet_rpc', rpcUrl, genesisHash, finality,
  program: program.toBase58(), project: project.toBase58(), mint: paymentMint.publicKey.toBase58(), decimals, symbol: 'TEST-USD',
  signer: signer.publicKey.toBase58(), recipient: recipient.publicKey.toBase58(), amountRaw: String(amount),
  setup: { accountsSignature: setupAccounts, initializeSignature, fundingSignature: funding, ...setupEvidence },
  before, singleOwner, afterOwner, controlled, afterControlled,
};
await writeFile(output, JSON.stringify(fixture, null, 2) + '\n', { flag: 'wx' });
console.log(`Recorded ${singleOwner.signature} and ${controlled.signature}.`);
