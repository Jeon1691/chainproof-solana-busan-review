import {
  address, appendTransactionMessageInstruction, compileTransaction, createNoopSigner, createSolanaRpc, createTransactionMessage,
  getAddressEncoder, getProgramDerivedAddress, getTransactionEncoder, setTransactionMessageFeePayer, setTransactionMessageLifetimeUsingBlockhash,
  isSolanaError, SOLANA_ERROR__JSON_RPC__SERVER_ERROR_SEND_TRANSACTION_PREFLIGHT_FAILURE,
  type Address, type Instruction,
} from "@solana/kit";
import {
  RWA_CONTROL_ERROR__APPROVAL_CANCELLED, RWA_CONTROL_PROGRAM_ADDRESS, getApproveIssuanceInstruction, getApprovePaymentInstruction, getCancelPaymentInstruction,
  getIssueInstruction, getPayInstruction, getProposeIssuanceInstruction, getProposePaymentInstruction,
  getApproveRoleUpdateInstruction, getProposeRoleUpdateInstruction, getUpdateRoleInstruction, isRwaControlError,
} from "@chainproof/clients";
import {base64, type BrowserWallet} from "./wallet";
import type {components} from "./api.generated";

export type ControlConfig = components["schemas"]["ControlConfig"];
export type Action = components["schemas"]["ControlRequest"]["action"];
export type ControlInput = {
  action: Action;
  approvalId: string;
  amount?: string;
  documentHash?: string;
  expiresAtSlot?: string;
  recipient?: string;
  category?: string;
  role?: string;
  replacement?: string;
};

const tokenProgram = address("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const systemProgram = address("11111111111111111111111111111111");
const utf8 = new TextEncoder();
const addressEncoder = getAddressEncoder();

function fromHex(input: string, field: string) {
  if (!/^[0-9a-f]{64}$/.test(input)) throw new Error(`${field} 값은 32바이트 16진수입니다.`);
  return Uint8Array.from(input.match(/.{2}/g)!, (byte) => Number.parseInt(byte, 16));
}

function positiveInteger(input: string | undefined, field: string) {
  if (!input || !/^[1-9][0-9]{0,19}$/.test(input) || BigInt(input) >= 2n ** 64n) throw new Error(`${field}에 양의 정수를 입력하세요.`);
  return BigInt(input);
}

function testNetwork(cluster: string) {
  if (cluster === "devnet") return {chain: "solana:devnet" as const, endpoint: "https://api.devnet.solana.com"};
  const localhost = ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname);
  if (cluster === "localnet" && localhost) return {chain: "solana:localnet" as const, endpoint: "http://127.0.0.1:18899"};
  throw new Error("프로젝트의 Solana 테스트 네트워크를 확인하세요.");
}

async function derive(seed: string, project: Address, id?: Uint8Array) {
  const seeds = [utf8.encode(seed), Uint8Array.from(addressEncoder.encode(project))];
  if (id) seeds.push(Uint8Array.from(id));
  const [derived] = await getProgramDerivedAddress({programAddress: RWA_CONTROL_PROGRAM_ADDRESS, seeds});
  return derived;
}

async function buildInstruction(config: ControlConfig, input: ControlInput, wallet: BrowserWallet): Promise<Instruction> {
  if (!config.projectAccount || config.program !== RWA_CONTROL_PROGRAM_ADDRESS) throw new Error("프로젝트 계정 또는 프로그램 주소를 확인할 수 없습니다.");
  const project = address(config.projectAccount);
  const signer = createNoopSigner(address(wallet.address));
  const id = fromHex(input.approvalId, "승인 ID");
  switch (input.action) {
    case "propose_issuance":
      return getProposeIssuanceInstruction({project, issuanceApproval: await derive("issuance", project, id), proposer: signer, rwaMint: address(config.rwaMint || ""), recipient: address(input.recipient || ""), systemProgram, id, documentHash: fromHex(input.documentHash || "", "근거 문서 해시"), amount: positiveInteger(input.amount, "수량"), expiresAtSlot: positiveInteger(input.expiresAtSlot, "만료 슬롯")});
    case "approve_issuance":
      return getApproveIssuanceInstruction({project, issuanceApproval: await derive("issuance", project, id), approver: signer});
    case "issue":
      return getIssueInstruction({project, issuanceApproval: await derive("issuance", project, id), executor: signer, rwaMint: address(config.rwaMint || ""), recipient: address(input.recipient || ""), mintAuthority: await derive("mint_authority", project), tokenProgram, amount: positiveInteger(input.amount, "수량")});
    case "propose_payment":
      return getProposePaymentInstruction({project, paymentApproval: await derive("payment", project, id), proposer: signer, paymentMint: address(config.paymentMint || ""), recipient: address(input.recipient || ""), systemProgram, id, documentHash: fromHex(input.documentHash || "", "근거 문서 해시"), amount: positiveInteger(input.amount, "금액"), expiresAtSlot: positiveInteger(input.expiresAtSlot, "만료 슬롯"), category: Number(input.category)});
    case "propose_role_update":
      if (!/^[0-3]$/.test(input.role || "")) throw new Error("교체할 역할을 선택하세요.");
      return getProposeRoleUpdateInstruction({project, roleUpdate: await derive("role_update", project, id), proposer: signer, systemProgram, id, role: Number(input.role), replacement: address(input.replacement || ""), expiresAtSlot: positiveInteger(input.expiresAtSlot, "만료 슬롯")});
    case "approve_role_update":
      return getApproveRoleUpdateInstruction({project, roleUpdate: await derive("role_update", project, id), approver: signer});
    case "update_role":
      return getUpdateRoleInstruction({project, roleUpdate: await derive("role_update", project, id), executor: signer});
    case "approve_payment":
      return getApprovePaymentInstruction({project, paymentApproval: await derive("payment", project, id), approver: signer});
    case "cancel_payment":
      return getCancelPaymentInstruction({project, paymentApproval: await derive("payment", project, id), canceller: signer, reasonCode: 1});
    case "pay":
      return getPayInstruction({project, paymentApproval: await derive("payment", project, id), executor: signer, paymentMint: address(config.paymentMint || ""), vault: address(config.vaultAccount || ""), recipient: address(input.recipient || ""), vaultAuthority: await derive("vault_authority", project), tokenProgram, amount: positiveInteger(input.amount, "금액")});
  }
}

export async function prepareControl(config: ControlConfig, input: ControlInput, wallet: BrowserWallet) {
  const {endpoint, chain} = testNetwork(config.cluster);
  const instruction = await buildInstruction(config, input, wallet);
  const rpc = createSolanaRpc(endpoint);
  const {value: lifetime} = await rpc.getLatestBlockhash({commitment: "confirmed"}).send();
  const paid = setTransactionMessageFeePayer(address(wallet.address), createTransactionMessage({version: 0}));
  const message = appendTransactionMessageInstruction(instruction, setTransactionMessageLifetimeUsingBlockhash(lifetime, paid));
  const transaction = compileTransaction(message);
  const wire = Uint8Array.from(getTransactionEncoder().encode(transaction));
  return {
    transactionMessage: base64(Uint8Array.from(transaction.messageBytes)),
    async signAndSubmit() {
      const signed = await wallet.signTransaction(wire.slice(), chain);
      if (signed.length !== wire.length || signed[0] !== 1 || signed.subarray(65).some((byte, i) => byte !== wire[i + 65])) {
        throw new Error("지갑이 서명한 거래의 내용이 제출할 거래와 일치하지 않습니다.");
      }
      try {
        return await rpc.sendTransaction(base64(signed) as Parameters<typeof rpc.sendTransaction>[0], {encoding: "base64", preflightCommitment: "confirmed"}).send();
      } catch (error) {
        if (isSolanaError(error, SOLANA_ERROR__JSON_RPC__SERVER_ERROR_SEND_TRANSACTION_PREFLIGHT_FAILURE) &&
            isRwaControlError(error.cause, message, RWA_CONTROL_ERROR__APPROVAL_CANCELLED)) {
          throw new Error("사전 확인에서 거부됐습니다. 취소된 지급 승인입니다 (6003).", {cause: error});
        }
        throw error;
      }
    },
  };
}
