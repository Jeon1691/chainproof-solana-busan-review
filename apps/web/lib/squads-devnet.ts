import bs58 from "bs58";
import {Connection, Keypair, PublicKey, SystemProgram, Transaction} from "@solana/web3.js";
import {accounts, getMultisigPda, getProgramConfigPda, getVaultPda, instructions, types} from "@sqds/multisig";
import type {BrowserWallet} from "./wallet";

const program = new PublicKey("SQDS4ep65T869zMMBKyuUq6aD6EgTu8psMjkvj52pCf");
const rpc = new Connection("https://api.devnet.solana.com", {commitment: "finalized", disableRetryOnRateLimit: true});
const vaultIndex = 0;

type Policy = {members: PublicKey[]; threshold: number; seconds: number};
export type PreparedMultisig = {policy: Policy; treasury: PublicKey; creationFee: string};
export type MultisigReceipt = {
  signature: string;
  multisig: PublicKey;
  vault: PublicKey;
  createKey: PublicKey;
  policy: Policy;
  lastValidBlockHeight: number;
};

export function validateMultisig(addresses: string[], threshold: number, hours: number): Policy {
  const members = addresses.map((address, index) => {
    try {
      const key = new PublicKey(address.trim());
      if (!PublicKey.isOnCurve(key.toBytes())) throw new Error();
      return key;
    } catch {
      throw new Error(`서명자 ${index + 1}에 유효한 Solana 지갑 공개 주소를 입력하세요.`);
    }
  });
  if (new Set(members.map(key => key.toBase58())).size !== members.length) throw new Error("서명자마다 다른 지갑 주소를 입력하세요.");
  if (members.length < 2 || members.length > 6 || !Number.isInteger(threshold) || threshold < 2 || threshold > members.length) {
    throw new Error("필요한 서명 수는 2명 이상이며 전체 서명자 수 이하여야 합니다.");
  }
  if (!Number.isInteger(hours) || hours < 0 || hours > 168) throw new Error("실행 대기 시간은 0~168 사이의 정수로 입력하세요.");
  return {members, threshold, seconds: hours * 3600};
}

export async function prepareMultisig(policy: Policy): Promise<PreparedMultisig> {
  const [config] = getProgramConfigPda({programId: program});
  const [genesis, programInfo, configInfo] = await Promise.all([
    rpc.getGenesisHash(), rpc.getAccountInfo(program), rpc.getAccountInfo(config),
  ]);
  if (genesis !== "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG" || !programInfo?.executable || !configInfo?.owner.equals(program)) {
    throw new Error("Devnet의 Squads v4 설정을 확인할 수 없습니다.");
  }
  const [settings] = accounts.ProgramConfig.fromAccountInfo(configInfo);
  return {policy, treasury: settings.treasury, creationFee: settings.multisigCreationFee.toString()};
}

export async function signMultisig(prepared: PreparedMultisig, wallet: BrowserWallet) {
  const {policy, treasury} = prepared;
  const creator = new PublicKey(wallet.address);
  const createKey = Keypair.generate();
  const [multisig] = getMultisigPda({createKey: createKey.publicKey, programId: program});
  const [vault] = getVaultPda({multisigPda: multisig, index: vaultIndex, programId: program});
  const latest = await rpc.getLatestBlockhash();
  const transaction = new Transaction({feePayer: creator, ...latest}).add(instructions.multisigCreateV2({
    treasury, creator, multisigPda: multisig, createKey: createKey.publicKey, programId: program,
    configAuthority: null, threshold: policy.threshold, timeLock: policy.seconds, rentCollector: null,
    members: policy.members.map(key => ({key, permissions: types.Permissions.all()})),
  }));
  transaction.partialSign(createKey);
  const original = transaction.serializeMessage();
  const encoded = transaction.serialize({requireAllSignatures: false});
  const response = await wallet.signTransaction(encoded, "solana:devnet");
  const signed = Transaction.from(response);
  if (!original.equals(signed.serializeMessage())) throw new Error("지갑이 반환한 거래의 내용이 검토한 내용과 다릅니다.");
  // Some wallets return only their signature. Restore the ephemeral signer and verify both.
  signed.partialSign(createKey);
  if (!signed.signature || !signed.verifySignatures()) throw new Error("거래에 필요한 지갑 서명을 확인하지 못했습니다.");
  const receipt: MultisigReceipt = {
    signature: bs58.encode(signed.signature), multisig, vault, createKey: createKey.publicKey,
    policy, lastValidBlockHeight: latest.lastValidBlockHeight,
  };
  return {bytes: signed.serialize(), receipt};
}

export async function submitMultisig(bytes: Uint8Array, signature: string) {
  if (await rpc.sendRawTransaction(bytes, {preflightCommitment: "confirmed", maxRetries: 2}) !== signature) {
    throw new Error("RPC가 반환한 서명을 확인할 수 없습니다.");
  }
}

export async function verifyMultisig(receipt: MultisigReceipt): Promise<"finalized" | "pending" | "failed" | "expired"> {
  const [status] = (await rpc.getSignatureStatuses([receipt.signature], {searchTransactionHistory: true})).value;
  if (!status) {
    const height = await rpc.getBlockHeight();
    return height > receipt.lastValidBlockHeight ? "expired" : "pending";
  }
  if (status.confirmationStatus !== "finalized") return "pending";
  if (status.err) return "failed";
  const info = await rpc.getAccountInfo(receipt.multisig, {commitment: "finalized", minContextSlot: status.slot});
  if (!info?.owner.equals(program)) throw new Error("Squads 멀티시그 계정을 확인할 수 없습니다.");
  const [multisig] = accounts.Multisig.fromAccountInfo(info);
  const {policy} = receipt;
  const expectedKeys = new Set(policy.members.map(key => key.toBase58()));
  const sameMembers = multisig.members.length === expectedKeys.size && multisig.members.every(member =>
    expectedKeys.delete(member.key.toBase58()) && member.permissions.mask === types.Permissions.all().mask);
  if (!multisig.createKey.equals(receipt.createKey) || !multisig.configAuthority.equals(SystemProgram.programId) ||
      multisig.threshold !== policy.threshold || multisig.timeLock !== policy.seconds || !sameMembers) {
    throw new Error("확정된 멀티시그 설정을 다시 확인해야 합니다.");
  }
  return "finalized";
}
