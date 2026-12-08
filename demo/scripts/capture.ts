import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { setTimeout as pause } from 'node:timers/promises';
import {
  ApprovalStatus,
  RWA_CONTROL_PROGRAM_ADDRESS,
  findIssuanceApprovalPda,
  findPaymentApprovalPda,
  getApproveIssuanceInstruction,
  getApprovePaymentInstruction,
  getCancelPaymentInstruction,
  getInitializeProjectInstruction,
  getIssuanceApprovalDecoder,
  getIssueInstruction,
  getPayInstruction,
  getPaymentApprovalDecoder,
  getProjectDecoder,
  getProposeIssuanceInstruction,
  getProposePaymentInstruction,
  RWA_CONTROL_ERROR__AMOUNT_MISMATCH,
  RWA_CONTROL_ERROR__APPROVAL_CONSUMED,
  RWA_CONTROL_ERROR__CATEGORY_CAP_EXCEEDED,
} from '@chainproof/clients';
import { address, createNoopSigner, isSignerRole, isWritableRole, type Instruction } from '@solana/kit';
import {
  ACCOUNT_SIZE,
  createInitializeAccountInstruction,
  createInitializeMintInstruction,
  createMintToCheckedInstruction,
  createTransferCheckedInstruction,
  MINT_SIZE,
  TOKEN_PROGRAM_ID,
} from '@solana/spl-token';
import { ComputeBudgetProgram, Connection, Keypair, PublicKey, SystemProgram, Transaction, TransactionInstruction } from '@solana/web3.js';

const hash = (input: string | Uint8Array) => createHash('sha256').update(input).digest();
const base58 = (key: Keypair | PublicKey) => (key instanceof Keypair ? key.publicKey : key).toBase58();
const addr = (key: Keypair | PublicKey) => address(base58(key));
const signer = (key: Keypair) => createNoopSigner(addr(key));
const program = new PublicKey(RWA_CONTROL_PROGRAM_ADDRESS);
const cluster = process.env.CHAINPROOF_CAPTURE_CLUSTER ?? 'localnet';
const localPaymentDelay = Number(process.env.CHAINPROOF_CAPTURE_LOCALNET_DELAY_SLOTS ?? 8);
assert.ok(Number.isSafeInteger(localPaymentDelay) && localPaymentDelay > 0 && localPaymentDelay <= 120, 'Localnet payment delay must be between 1 and 120 slots.');
const captureProjectId = process.env.CHAINPROOF_CAPTURE_PROJECT_ID ?? 'busan-demo';
assert.match(captureProjectId, /^[a-z0-9]+(?:-[a-z0-9]+)*$/, 'Use a lowercase, hyphen-separated project ID.');
const rpc = process.env.SOLANA_RPC_URL ?? 'http://127.0.0.1:18899';
const output = resolve(process.argv[2] ?? 'local-output');
const isLoopback = ['localhost', '127.0.0.1', '[::1]'].includes(new URL(rpc).hostname);
assert.ok(cluster === 'devnet' || (cluster === 'localnet' && isLoopback), 'Only a loopback validator or explicit devnet is supported.');
const connection = new Connection(rpc, 'confirmed');

if (cluster === 'devnet') {
  assert.equal(await connection.getGenesisHash(), 'EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG');
  assert.ok(process.env.CHAINPROOF_CAPTURE_PAYER, 'A funded devnet-only payer keypair file is required.');
}
assert.ok((await connection.getAccountInfo(program))?.executable, 'Deploy the exact ChainProof build on the chosen test network before capturing.');
await mkdir(output, { mode: 0o700 });
const file = (name: string, data: unknown) => writeFile(resolve(output, name), JSON.stringify(data, null, 2) + '\n', { flag: 'wx', mode: 0o600 });

const payer = process.env.CHAINPROOF_CAPTURE_PAYER
  ? Keypair.fromSecretKey(Uint8Array.from(JSON.parse(await readFile(process.env.CHAINPROOF_CAPTURE_PAYER, 'utf8'))))
  : Keypair.generate();

async function role(keyName: string) {
  const keyfile = process.env[`CHAINPROOF_CAPTURE_${keyName.toUpperCase()}`];
  if (keyfile) {
    return Keypair.fromSecretKey(Uint8Array.from(JSON.parse(await readFile(keyfile, 'utf8'))));
  }
  const key = Keypair.generate();
  await file(`${keyName}.local-keypair.json`, [...key.secretKey]);
  return key;
}

const [requester, approver, executor, auditor] = await Promise.all(['requester', 'approver', 'executor', 'auditor'].map(role));
assert.equal(new Set([requester, approver, executor, auditor].map(base58)).size, 4, 'Use four separate test role keys.');
if (!process.env.CHAINPROOF_CAPTURE_PAYER) {
  const airdrop = await connection.requestAirdrop(payer.publicKey, 2_000_000_000);
  const proof = await connection.confirmTransaction({ ...await connection.getLatestBlockhash(), signature: airdrop });
  assert.equal(proof.value.err, null);
}
assert.ok(await connection.getBalance(payer.publicKey) >= 150_000_000, 'The test payer needs at least 0.15 SOL to run the capture.');

const projectId = randomBytes(32);
const [project] = PublicKey.findProgramAddressSync([Buffer.from('project'), requester.publicKey.toBuffer(), projectId], program);
const derive = (seed: string) => PublicKey.findProgramAddressSync([Buffer.from(seed), project.toBuffer()], program)[0];
const vault = derive('vault');
const mintAuthority = derive('mint_authority');
const vaultAuthority = derive('vault_authority');
const rwaMint = Keypair.generate();
const paymentMint = Keypair.generate();
const source = Keypair.generate();
const installation = Keypair.generate();
const metering = Keypair.generate();
const rwaRecipient = Keypair.generate();
const controlConfig = {
  project: {
    projectId: captureProjectId, cluster, publicDemo: captureProjectId === 'busan-demo',
    program: program.toBase58(), projectAccount: project.toBase58(),
    vaultAccount: vault.toBase58(), paymentMint: base58(paymentMint), paymentDecimals: 2,
    rwaMint: base58(rwaMint), rwaDecimals: 0, sources: [] as { address: string; seedSignature: string }[],
    auditAccounts: [base58(rwaMint), base58(paymentMint)], spendCap: 2_000_000, initialVaultBalance: 0,
    paymentDelaySlots: cluster === 'devnet' ? 150 : localPaymentDelay,
    categories: [
      { categoryId: 'installation', cap: 1_200_000, recipients: [base58(installation)] },
      { categoryId: 'metering', cap: 300_000, recipients: [base58(metering)] },
    ],
  },
  invoices: [] as Record<string, unknown>[],
};
type Capture = { signature: string; finality: 'confirmed' | 'finalized'; observedAt: string; responseBody: string };
type Step = { label: string; observedAt: string; verifiedSlot: string; complete: boolean; observations: Capture[] };
const steps: Step[] = [];
let observations: Capture[] = [];
let toFinalize: string[] = [];
let signatureNonce = 0;

function ix(item: Instruction): TransactionInstruction {
  return new TransactionInstruction({
    programId: new PublicKey(item.programAddress),
    data: Buffer.from(item.data ?? []),
    keys: (item.accounts ?? []).map(meta => ({
      pubkey: new PublicKey(meta.address), isSigner: isSignerRole(meta.role), isWritable: isWritableRole(meta.role),
    })),
  });
}

async function capture(signature: string, finality: Capture['finality']) {
  for (let attempt = 0; attempt < 80; attempt++) {
    const response = await fetch(rpc, {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        jsonrpc: '2.0', id: 1, method: 'getTransaction',
        params: [signature, { encoding: 'jsonParsed', commitment: finality, maxSupportedTransactionVersion: 0 }],
      }),
      signal: AbortSignal.timeout(10_000),
    });
    if (response.ok) {
      const responseBody = await response.text();
      if (JSON.parse(responseBody).result) {
        observations.push({ signature, finality, observedAt: new Date().toISOString(), responseBody });
        return;
      }
    }
    await pause(400);
  }
  throw new Error(`RPC did not return the ${finality} record for ${signature}`);
}

async function waitForSignatureStatuses(signatures: string[], finality: Capture['finality']) {
  for (let attempt = 0; attempt < 80; attempt++) {
    const { value: statuses } = await connection.getSignatureStatuses(signatures);
    if (statuses.every(status => status?.confirmationStatus === 'finalized'
      || (finality === 'confirmed' && status?.confirmationStatus === 'confirmed'))) return statuses;
    await pause(cluster === 'devnet' ? 1000 : 250);
  }
  throw new Error(`RPC did not report ${finality} status for ${signatures.join(', ')}`);
}

async function send(
  label: string,
  instructions: TransactionInstruction[],
  signers: Keypair[] = [],
  options: { expectedError?: number; finality?: Capture['finality']; record?: boolean } = {},
) {
  const latest = await connection.getLatestBlockhash();
  const tx = new Transaction({ feePayer: payer.publicKey, blockhash: latest.blockhash, lastValidBlockHeight: latest.lastValidBlockHeight });
  tx.add(ComputeBudgetProgram.setComputeUnitPrice({ microLamports: ++signatureNonce }), ...instructions);
  tx.sign(payer, ...signers);
  const signature = await connection.sendRawTransaction(tx.serialize(), { skipPreflight: options.expectedError !== undefined });
  const finality = options.finality ?? 'finalized';
  if (options.expectedError === undefined) {
    const result = await connection.confirmTransaction({ ...latest, signature }, 'confirmed');
    assert.equal(result.value.err, null, label);
  } else {
    const [status] = await waitForSignatureStatuses([signature], 'confirmed');
    assert.deepEqual(status?.err, { InstructionError: [1, { Custom: options.expectedError }] }, label);
  }
  if (options.record !== false) {
    if (finality === 'finalized') toFinalize.push(signature);
    else await capture(signature, finality);
  }
  console.log(label, signature);
  return signature;
}

async function step(label: string) {
  if (toFinalize.length > 0) {
    await waitForSignatureStatuses(toFinalize, 'finalized');
    for (const signature of toFinalize) await capture(signature, 'finalized');
  }
  toFinalize = [];
  steps.push({
    label, observedAt: new Date().toISOString(), verifiedSlot: String(await connection.getSlot('finalized')),
    complete: true, observations,
  });
  observations = [];
}

const tokenBytes = await connection.getMinimumBalanceForRentExemption(ACCOUNT_SIZE);
const mintBytes = await connection.getMinimumBalanceForRentExemption(MINT_SIZE);
const createTokenAccount = (account: Keypair, space: number, lamports: number) => SystemProgram.createAccount({
  fromPubkey: payer.publicKey, newAccountPubkey: account.publicKey, space, lamports, programId: TOKEN_PROGRAM_ID,
});

const separateRoles = [requester, approver, executor, auditor].filter(key => !key.publicKey.equals(payer.publicKey));
const roleAccounts = await connection.getMultipleAccountsInfo(separateRoles.map(key => key.publicKey));
const roleFunding = separateRoles.flatMap((key, index) => {
  const targetBalance = key === requester ? 60_000_000 : 8_000_000;
  const lamports = targetBalance - (roleAccounts[index]?.lamports ?? 0);
  return lamports > 0 ? [SystemProgram.transfer({ fromPubkey: payer.publicKey, toPubkey: key.publicKey, lamports })] : [];
});
if (roleFunding.length > 0) await send('테스트 역할 계정에 실행 수수료 예치', roleFunding, [], { record: false });

const mintSetup = await send('테스트 mint 두 개 초기화', [
  createTokenAccount(rwaMint, MINT_SIZE, mintBytes),
  createInitializeMintInstruction(rwaMint.publicKey, 0, mintAuthority, null),
  createTokenAccount(paymentMint, MINT_SIZE, mintBytes),
  createInitializeMintInstruction(paymentMint.publicKey, 2, payer.publicKey, null),
], [rwaMint, paymentMint]);
const owner = payer.publicKey;
await send('시험 수취 토큰 계정 초기화', [
  ...[source, installation, metering].flatMap(account => [
    createTokenAccount(account, ACCOUNT_SIZE, tokenBytes),
    createInitializeAccountInstruction(account.publicKey, paymentMint.publicKey, owner),
  ]),
  createTokenAccount(rwaRecipient, ACCOUNT_SIZE, tokenBytes),
  createInitializeAccountInstruction(rwaRecipient.publicKey, rwaMint.publicKey, owner),
], [source, installation, metering, rwaRecipient]);
const init = await send('사업 금고·증빙 정책 초기화', [
  ix(getInitializeProjectInstruction({
    project: addr(project), requester: signer(requester), rwaMint: addr(rwaMint), paymentMint: addr(paymentMint),
    vault: addr(vault), mintAuthority: addr(mintAuthority), vaultAuthority: addr(vaultAuthority),
    installationRecipient: addr(installation), meteringRecipient: addr(metering),
    projectId, approver: addr(approver), executor: addr(executor), auditor: addr(auditor),
    projectCap: 2_000_000n, installationCap: 1_200_000n, meteringCap: 300_000n,
    delaySlots: BigInt(controlConfig.project.paymentDelaySlots),
  })),
], [requester]);
controlConfig.project.sources = [
  { address: program.toBase58(), seedSignature: init },
  { address: vault.toBase58(), seedSignature: init },
  ...[rwaMint, paymentMint].map(mint => ({ address: base58(mint), seedSignature: mintSetup })),
];

await send('20,000 TEST-USD 입금', [
  createMintToCheckedInstruction(paymentMint.publicKey, source.publicKey, owner, 2_000_000n, 2),
  createTransferCheckedInstruction(source.publicKey, paymentMint.publicKey, vault, owner, 2_000_000n, 2),
]);

const approvalId = (tag: string) => hash(`${project.toBase58()}:${tag}`);
const doc = async (tag: string) => hash(await readFile(new URL(`../invoices/${tag}.json`, import.meta.url)));
const expiry = async () => BigInt(await connection.getSlot()) + 2_000n;
const state = async (account: PublicKey) => (await connection.getAccountInfo(account, 'confirmed'))!.data;

async function registerInvoice(tag: 'installation' | 'metering', amount: bigint) {
  const recipient = tag === 'installation' ? installation : metering;
  controlConfig.invoices.push({
    projectId: captureProjectId, paymentId: approvalId(tag).toString('hex'), categoryId: tag,
    recipientAccount: base58(recipient), mint: base58(paymentMint), amountRaw: String(amount),
    documentHash: (await doc(tag)).toString('hex'), version: 1,
  });
}

if (process.argv.includes('--setup-only')) {
  await registerInvoice('installation', 1_200_000n);
  await registerInvoice('metering', 300_000n);
  await step('테스트 사업비 입금');
  await writeOutput();
  process.exit(0);
}


const issueId = approvalId('issuance');
const [issuanceApproval] = await findIssuanceApprovalPda({ project: addr(project), id: issueId });
await send('RWA 발행 기안', [ix(getProposeIssuanceInstruction({
  project: addr(project), issuanceApproval, proposer: signer(requester), rwaMint: addr(rwaMint), recipient: addr(rwaRecipient),
  id: issueId, documentHash: await doc('issuance'), amount: 1000n, expiresAtSlot: await expiry(),
}))], [requester]);
await reach(BigInt(await connection.getSlot()) + 1n);
await send('RWA 발행 결재', [ix(getApproveIssuanceInstruction({ project: addr(project), issuanceApproval, approver: signer(approver) }))], [approver]);
const issue = (amount: bigint) => ix(getIssueInstruction({
  project: addr(project), issuanceApproval, executor: signer(requester), rwaMint: addr(rwaMint),
  mintAuthority: addr(mintAuthority), recipient: addr(rwaRecipient), amount,
}));
await send('1,200 발행 요청 거부', [issue(1_200n)], [requester], { expectedError: RWA_CONTROL_ERROR__AMOUNT_MISMATCH });
assert.equal(getIssuanceApprovalDecoder().decode(await state(new PublicKey(issuanceApproval))).body.status, ApprovalStatus.Approved);
await send('1,000 RWA 정상 발행', [issue(1_000n)], [requester]);
await send('소비된 승인 재사용 거부', [issue(1_000n)], [requester], { expectedError: RWA_CONTROL_ERROR__APPROVAL_CONSUMED });
assert.equal((await connection.getTokenSupply(rwaMint.publicKey)).value.amount, '1000');
await step('사업비 입금과 발행');

async function prepare(tag: string, category: 0 | 1, amount: bigint, finality: Capture['finality'] = 'finalized') {
  const id = approvalId(tag);
  const [paymentApproval] = await findPaymentApprovalPda({ project: addr(project), id });
  const recipient = category === 0 ? installation : metering;
  const documentHash = await doc(category === 0 ? 'installation' : 'metering');
  if (tag === 'installation' || tag === 'metering') await registerInvoice(tag, amount);
  await send(`${tag} 지급 기안`, [ix(getProposePaymentInstruction({
    project: addr(project), paymentApproval, proposer: signer(requester), paymentMint: addr(paymentMint),
    recipient: addr(recipient), id, documentHash, amount, expiresAtSlot: await expiry(), category,
  }))], [requester]);
  await reach(BigInt(await connection.getSlot()) + 1n);
  await send(`${tag} 지급 결재`, [ix(getApprovePaymentInstruction({
    project: addr(project), paymentApproval, approver: signer(approver),
  }))], [approver], { finality });
  const approvalState = getPaymentApprovalDecoder().decode(await state(new PublicKey(paymentApproval)));
  return {
    paymentApproval,
    executeAfter: approvalState.executeAfterSlot,
    instruction: ix(getPayInstruction({
      project: addr(project), paymentApproval, executor: signer(executor), paymentMint: addr(paymentMint),
      vault: addr(vault), recipient: addr(recipient), vaultAuthority: addr(vaultAuthority), amount,
    })),
  };
}

async function reach(slot: bigint) {
  await pause(300);
  for (let attempt = 0; attempt < 350; attempt++) {
    if (BigInt(await connection.getSlot()) >= slot) return;
    await pause(400);
  }
  throw new Error(`Execution slot ${slot} not reached`);
}

const installationPayment = await prepare('installation', 0, 1_200_000n);
await reach(installationPayment.executeAfter);
await send('설치비 12,000 확정 지급', [installationPayment.instruction], [executor]);
assert.equal((await connection.getTokenAccountBalance(vault)).value.amount, '800000');
await step('설치비 지급 확정');

const meter = await prepare('metering', 1, 300_000n);
await reach(meter.executeAfter);
const meterSignature = await send('계측비 3,000 지급 확인 중', [meter.instruction], [executor], { finality: 'confirmed' });
await step('계측비 지급 확인 중');
await capture(meterSignature, 'finalized');
assert.equal((await connection.getTokenAccountBalance(vault)).value.amount, '500000');
await step('계측비 지급 확정');

const extra = await prepare('extra-metering', 1, 50_000n);
await reach(extra.executeAfter);
await send('한도 초과 500 지급 거부', [extra.instruction], [executor], { expectedError: RWA_CONTROL_ERROR__CATEGORY_CAP_EXCEEDED });
assert.equal((await connection.getTokenAccountBalance(vault)).value.amount, '500000');
assert.equal(getProjectDecoder().decode(await state(project)).projectUsed, 1_500_000n);
await step('추가 지급 거부 및 금고 잔액 보존');

if (cluster === 'devnet') {
  const waiting = await prepare('audit-cancel', 1, 10_000n, 'confirmed');
  await send('감사자 실행 대기 지급 취소', [ix(getCancelPaymentInstruction({
    project: addr(project), paymentApproval: waiting.paymentApproval, canceller: signer(auditor), reasonCode: 1,
  }))], [auditor]);
  await step('감사자 취소');
}

await writeOutput();

async function writeOutput() {
  await file('live.json', controlConfig);
  await file('replay.json', {
    schemaVersion: 1, scenarioId: `busan-${cluster}-capture`, rulesVersion: 'chainproof-v1',
    provenance: cluster === 'devnet' ? 'devnet_rpc' : 'localnet_rpc', ...controlConfig, steps,
  });
  await file('accounts.json', {
    project: project.toBase58(), issuerRecipient: base58(rwaRecipient),
    requester: base58(requester), approver: base58(approver), executor: base58(executor), auditor: base58(auditor),
  });
  console.log('Captured raw RPC, project configuration, invoices and replay frames in', output);
}
