import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import {
  ApprovalStatus,
  findIssuanceApprovalPda,
  findPaymentApprovalPda,
  findRoleUpdatePda,
  getApproveIssuanceInstruction,
  getApprovePaymentInstruction,
  getApproveRoleUpdateInstruction,
  getCancelPaymentInstruction,
  getInitializeProjectInstruction,
  getIssuanceApprovalDecoder,
  getIssueInstruction,
  getPayInstruction,
  getPaymentApprovalDecoder,
  getProjectDecoder,
  getProposeIssuanceInstruction,
  getProposePaymentInstruction,
  getProposeRoleUpdateInstruction,
  getUpdateRoleInstruction,
  RWA_CONTROL_PROGRAM_ADDRESS,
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
import { Keypair, PublicKey, SystemProgram, TransactionInstruction } from '@solana/web3.js';

export const programId = new PublicKey(RWA_CONTROL_PROGRAM_ADDRESS);
export const tokenProgram = address(TOKEN_PROGRAM_ID.toBase58());
export const kitKey = (key: Keypair | PublicKey) => address((key instanceof Keypair ? key.publicKey : key).toBase58());
export const signer = (key: Keypair) => createNoopSigner(kitKey(key));
export const digest = (text: string) => createHash('sha256').update(text).digest();

export function toWeb3(instruction: Instruction): TransactionInstruction {
  return new TransactionInstruction({
    programId: new PublicKey(instruction.programAddress),
    keys: (instruction.accounts ?? []).map(({ address, role }) => ({
      pubkey: new PublicKey(address),
      isSigner: isSignerRole(role),
      isWritable: isWritableRole(role),
    })),
    data: Buffer.from(instruction.data ?? []),
  });
}

export type Result = { error: unknown; logs: readonly string[] };
export interface TestRuntime {
  payer: Keypair;
  fund(keys: Keypair[]): Promise<void>;
  rent(space: number): Promise<number>;
  slot(): Promise<bigint>;
  reachSlot(slot: bigint): Promise<void>;
  data(key: PublicKey): Promise<Uint8Array | null>;
  send(instructions: TransactionInstruction[], signers: Keypair[]): Promise<Result>;
}

export async function mustSucceed(runtime: TestRuntime, instructions: TransactionInstruction[], ...signers: Keypair[]) {
  const result = await runtime.send(instructions, signers);
  assert.equal(result.error, null, result.logs.join('\n'));
}

export async function mustFail(runtime: TestRuntime, reason: string | RegExp, instructions: TransactionInstruction[], ...signers: Keypair[]) {
  const result = await runtime.send(instructions, signers);
  assert.notEqual(result.error, null);
  assert.match(`${JSON.stringify(result.error)}\n${result.logs.join('\n')}`, typeof reason === 'string' ? new RegExp(reason) : reason);
}

async function read(runtime: TestRuntime, key: PublicKey) {
  const data = await runtime.data(key);
  assert.ok(data, `Missing account ${key.toBase58()}`);
  return Buffer.from(data);
}

export async function setup(runtime: TestRuntime, configuration: { projectCap?: bigint; installationCap?: bigint; meteringCap?: bigint; funding?: bigint } = {}) {
  const requester = Keypair.generate();
  const approver = Keypair.generate();
  const executor = Keypair.generate();
  const auditor = Keypair.generate();
  const nextApprover = Keypair.generate();
  const rwaMintKey = Keypair.generate();
  const paymentMintKey = Keypair.generate();
  const installationKey = Keypair.generate();
  const meteringKey = Keypair.generate();
  const unauthorizedKey = Keypair.generate();
  const rwaRecipientKey = Keypair.generate();
  const otherRwaKey = Keypair.generate();
  const projectId = digest('validator-fixture');
  const [projectKey] = PublicKey.findProgramAddressSync([Buffer.from('project'), requester.publicKey.toBuffer(), projectId], programId);
  const project = kitKey(projectKey);
  const [mintAuthorityKey] = PublicKey.findProgramAddressSync([Buffer.from('mint_authority'), projectKey.toBuffer()], programId);
  const [vaultAuthorityKey] = PublicKey.findProgramAddressSync([Buffer.from('vault_authority'), projectKey.toBuffer()], programId);
  const [vaultKey] = PublicKey.findProgramAddressSync([Buffer.from('vault'), projectKey.toBuffer()], programId);
  const rwaMint = kitKey(rwaMintKey);
  const paymentMint = kitKey(paymentMintKey);
  const vault = kitKey(vaultKey);
  const mintAuthority = kitKey(mintAuthorityKey);
  const vaultAuthority = kitKey(vaultAuthorityKey);
  const delaySlots = 4n;
  await runtime.fund([runtime.payer, requester, approver, executor, auditor, nextApprover]);

  const mintRent = await runtime.rent(MINT_SIZE);
  const tokenRent = await runtime.rent(ACCOUNT_SIZE);
  function create(key: Keypair, space: number, lamports: number) {
    return SystemProgram.createAccount({
      fromPubkey: runtime.payer.publicKey, newAccountPubkey: key.publicKey,
      space, lamports, programId: TOKEN_PROGRAM_ID,
    });
  }
  await mustSucceed(runtime, [
    create(rwaMintKey, MINT_SIZE, mintRent),
    createInitializeMintInstruction(rwaMintKey.publicKey, 0, mintAuthorityKey, null),
    create(paymentMintKey, MINT_SIZE, mintRent),
    createInitializeMintInstruction(paymentMintKey.publicKey, 2, runtime.payer.publicKey, null),
  ], rwaMintKey, paymentMintKey);
  for (const [recipient, mint] of [
    [installationKey, paymentMintKey], [meteringKey, paymentMintKey], [unauthorizedKey, paymentMintKey],
    [rwaRecipientKey, rwaMintKey], [otherRwaKey, rwaMintKey],
  ]) {
    await mustSucceed(runtime, [
      create(recipient, ACCOUNT_SIZE, tokenRent),
      createInitializeAccountInstruction(recipient.publicKey, mint.publicKey, recipient.publicKey),
    ], recipient);
  }
  await mustSucceed(runtime, [toWeb3(getInitializeProjectInstruction({
    project, requester: signer(requester), rwaMint, paymentMint, vault, mintAuthority, vaultAuthority,
    installationRecipient: kitKey(installationKey), meteringRecipient: kitKey(meteringKey), tokenProgram,
    projectId, approver: kitKey(approver), executor: kitKey(executor), auditor: kitKey(auditor),
    projectCap: configuration.projectCap ?? 2_000_000n,
    installationCap: configuration.installationCap ?? 1_200_000n,
    meteringCap: configuration.meteringCap ?? 300_000n, delaySlots,
  }))], requester);
  await mustSucceed(runtime, [createMintToCheckedInstruction(paymentMintKey.publicKey, vaultKey, runtime.payer.publicKey, configuration.funding ?? 2_000_000n, 2)]);

  const projectState = () => read(runtime, projectKey).then(data => getProjectDecoder().decode(data));
  const tokenAmount = (key: PublicKey) => read(runtime, key).then(data => data.readBigUInt64LE(64));
  const expires = async () => (await runtime.slot()) + 200n;
  const nextSlot = async () => runtime.reachSlot((await runtime.slot()) + 1n);
  const issueApproval = (approval: PublicKey) => read(runtime, approval).then(data => getIssuanceApprovalDecoder().decode(data));
  const payApproval = (approval: PublicKey) => read(runtime, approval).then(data => getPaymentApprovalDecoder().decode(data));
  const proposeIssue = async (tag: string, expiresAtSlot: bigint, proposer = requester) => {
    const id = digest(tag);
    const [issuanceApproval] = await findIssuanceApprovalPda({ project, id });
    return {
      key: new PublicKey(issuanceApproval),
      ix: toWeb3(getProposeIssuanceInstruction({
        project, issuanceApproval, proposer: signer(proposer), rwaMint,
        recipient: kitKey(rwaRecipientKey), id, documentHash: digest(`document:${tag}`), amount: 1000n, expiresAtSlot,
      })),
    };
  };
  const approveIssue = (key: PublicKey, actor = approver) => toWeb3(getApproveIssuanceInstruction({ project, issuanceApproval: kitKey(key), approver: signer(actor) }));
  const issue = (key: PublicKey, amount: bigint, recipient = rwaRecipientKey, actor = requester) => toWeb3(getIssueInstruction({
    project, issuanceApproval: kitKey(key), executor: signer(actor), rwaMint, recipient: kitKey(recipient), mintAuthority, tokenProgram, amount,
  }));
  const proposePay = async (tag: string, category: number, amount: bigint, recipient: Keypair, expiresAtSlot?: bigint) => {
    const id = digest(tag);
    const [paymentApproval] = await findPaymentApprovalPda({ project, id });
    return {
      key: new PublicKey(paymentApproval),
      ix: toWeb3(getProposePaymentInstruction({
        project, paymentApproval, proposer: signer(requester), paymentMint, recipient: kitKey(recipient),
        id, documentHash: digest(`document:${tag}`), amount, expiresAtSlot: expiresAtSlot ?? await expires(), category,
      })),
    };
  };
  const approvePay = (key: PublicKey, actor = approver) => toWeb3(getApprovePaymentInstruction({ project, paymentApproval: kitKey(key), approver: signer(actor) }));
  const pay = (key: PublicKey, amount: bigint, recipient: Keypair, actor = executor, selectedVault = vault) => toWeb3(getPayInstruction({
    project, paymentApproval: kitKey(key), executor: signer(actor), paymentMint, vault: selectedVault,
    recipient: kitKey(recipient), vaultAuthority, tokenProgram, amount,
  }));
  const cancelPay = (key: PublicKey, actor: Keypair) => toWeb3(getCancelPaymentInstruction({ project, paymentApproval: kitKey(key), canceller: signer(actor), reasonCode: 1 }));
  async function readyPayment(tag: string, category: number, amount: bigint, recipient: Keypair) {
    const proposed = await proposePay(tag, category, amount, recipient);
    await mustSucceed(runtime, [proposed.ix], requester);
    await nextSlot();
    await mustSucceed(runtime, [approvePay(proposed.key)], approver);
    return { ...proposed, executeAfter: (await payApproval(proposed.key)).executeAfterSlot };
  }
  return {
    requester, approver, executor, auditor, nextApprover, project,
    projectKey, vaultKey, delaySlots, paymentMintKey, installationKey, meteringKey,
    unauthorizedKey, rwaRecipientKey, otherRwaKey, projectState, tokenAmount, expires, nextSlot,
    issueApproval, payApproval, proposeIssue, approveIssue, issue, proposePay, approvePay,
    pay, cancelPay, readyPayment,
  };
}

export async function verifyLifecycle(runtime: TestRuntime) {
  const f = await setup(runtime);
  const { requester, approver, executor, auditor, nextApprover, installationKey, meteringKey, unauthorizedKey } = f;
  const issuance = await f.proposeIssue('rwa', await f.expires());
  await mustFail(runtime, 'SeparateApprovalSlot', [issuance.ix, f.approveIssue(issuance.key)], requester, approver);
  assert.equal(await runtime.data(issuance.key), null);
  await mustSucceed(runtime, [issuance.ix], requester);
  await f.nextSlot();
  await mustFail(runtime, 'SelfApproval', [f.approveIssue(issuance.key, requester)], requester);
  await mustSucceed(runtime, [f.approveIssue(issuance.key)], approver);
  await mustFail(runtime, 'AmountMismatch', [f.issue(issuance.key, 1_200n)], requester);
  await mustFail(runtime, 'RecipientMismatch', [f.issue(issuance.key, 1_000n, f.otherRwaKey)], requester);
  await mustFail(runtime, 'Unauthorized', [f.issue(issuance.key, 1_000n, f.rwaRecipientKey, executor)], executor);
  assert.equal((await f.issueApproval(issuance.key)).body.status, ApprovalStatus.Approved);
  await mustSucceed(runtime, [f.issue(issuance.key, 1_000n)], requester);
  await mustFail(runtime, 'ApprovalConsumed', [f.issue(issuance.key, 1_000n)], requester);
  assert.equal(await f.tokenAmount(f.rwaRecipientKey.publicKey), 1_000n);

  const unauthorized = await f.proposePay('unlisted', 1, 100n, unauthorizedKey);
  await mustFail(runtime, 'RecipientNotAllowed', [unauthorized.ix], requester);
  assert.equal(await runtime.data(unauthorized.key), null);
  const ordinaryVault = Keypair.generate();
  const tokenRent = await runtime.rent(ACCOUNT_SIZE);
  await mustSucceed(runtime, [
    SystemProgram.createAccount({
      fromPubkey: runtime.payer.publicKey, newAccountPubkey: ordinaryVault.publicKey,
      space: ACCOUNT_SIZE, lamports: tokenRent, programId: TOKEN_PROGRAM_ID,
    }),
    createInitializeAccountInstruction(ordinaryVault.publicKey, f.paymentMintKey.publicKey, requester.publicKey),
    createMintToCheckedInstruction(f.paymentMintKey.publicKey, ordinaryVault.publicKey, runtime.payer.publicKey, 2_000_000n, 2),
  ], ordinaryVault);
  await mustSucceed(runtime, [
    createTransferCheckedInstruction(ordinaryVault.publicKey, f.paymentMintKey.publicKey, unauthorizedKey.publicKey,
      requester.publicKey, 2_000_000n, 2),
  ], requester);
  assert.equal(await f.tokenAmount(ordinaryVault.publicKey), 0n);
  assert.equal(await f.tokenAmount(unauthorizedKey.publicKey), 2_000_000n);
  const direct = createTransferCheckedInstruction(f.vaultKey, f.paymentMintKey.publicKey, unauthorizedKey.publicKey, requester.publicKey, 2_000_000n, 2);
  await mustFail(runtime, /owner does not match|custom program error: 0x4/i, [direct], requester);
  assert.equal(await f.tokenAmount(f.vaultKey), 2_000_000n);

  const installation = await f.readyPayment('installation', 0, 1_200_000n, installationKey);
  await runtime.reachSlot(installation.executeAfter);
  await mustSucceed(runtime, [f.pay(installation.key, 1_200_000n, installationKey)], executor);
  assert.equal(await f.tokenAmount(f.vaultKey), 800_000n);
  const extra = await f.readyPayment('extra', 1, 50_000n, meteringKey);
  const metering = await f.readyPayment('metering', 1, 300_000n, meteringKey);
  await runtime.reachSlot(metering.executeAfter);
  await mustFail(runtime, 'RecipientMismatch', [f.pay(metering.key, 300_000n, unauthorizedKey)], executor);
  await mustFail(runtime, 'InvalidVault', [f.pay(metering.key, 300_000n, meteringKey, executor, kitKey(installationKey))], executor);
  await mustFail(runtime, 'Unauthorized', [f.pay(metering.key, 300_000n, meteringKey, requester)], requester);
  await mustSucceed(runtime, [f.pay(metering.key, 300_000n, meteringKey)], executor);
  await mustFail(runtime, 'CategoryCapExceeded', [f.pay(extra.key, 50_000n, meteringKey)], executor);
  await mustFail(runtime, 'ApprovalConsumed', [f.pay(metering.key, 300_000n, meteringKey)], executor);
  const state = await f.projectState();
  assert.equal(state.projectUsed, 1_500_000n);
  assert.equal(state.categories[0].used, 1_200_000n);
  assert.equal(state.categories[1].used, 300_000n);
  assert.equal(await f.tokenAmount(f.vaultKey), 500_000n);
  assert.equal((await f.payApproval(extra.key)).body.status, ApprovalStatus.Approved);

  const stale = await f.proposeIssue('stale', await f.expires());
  await mustSucceed(runtime, [stale.ix], requester);
  const roleId = digest('rotate-approver');
  const [roleUpdate] = await findRoleUpdatePda({ project: f.project, id: roleId });
  await mustSucceed(runtime, [toWeb3(getProposeRoleUpdateInstruction({
    project: f.project, roleUpdate, proposer: signer(requester), id: roleId, role: 1,
    replacement: kitKey(nextApprover), expiresAtSlot: await f.expires(),
  }))], requester);
  await f.nextSlot();
  await mustSucceed(runtime, [toWeb3(getApproveRoleUpdateInstruction({ project: f.project, roleUpdate, approver: signer(approver) }))], approver);
  const update = toWeb3(getUpdateRoleInstruction({ project: f.project, roleUpdate, executor: signer(requester) }));
  await runtime.reachSlot((await runtime.slot()) + f.delaySlots);
  await mustSucceed(runtime, [update], requester);
  assert.equal((await f.projectState()).approver, kitKey(nextApprover));
  await mustFail(runtime, 'Unauthorized', [f.approveIssue(stale.key)], approver);
  await mustFail(runtime, 'StaleApproval', [f.approveIssue(stale.key, nextApprover)], nextApprover);
  await mustFail(runtime, 'ApprovalConsumed', [update], requester);
}
