import bs58 from "bs58";
import {getWallets} from "@wallet-standard/app";
import {StandardConnect, type StandardConnectFeature} from "@wallet-standard/features";
import {SolanaSignMessage, SolanaSignTransaction, type SolanaSignMessageFeature, type SolanaSignTransactionFeature} from "@solana/wallet-standard-features";

export type TestWalletChain = "solana:devnet" | "solana:localnet";

export type BrowserWallet = {
  address: string;
  kind: "extension" | "temporary" | "imported";
  signMessage(message: Uint8Array): Promise<Uint8Array>;
  signTransaction(transaction: Uint8Array, chain: TestWalletChain): Promise<Uint8Array>;
};

export async function walletFromExtension(requiredChain?: TestWalletChain): Promise<BrowserWallet> {
  const wallet = getWallets().get().find((candidate) => candidate.name === "Phantom" && StandardConnect in candidate.features && SolanaSignMessage in candidate.features);
  if (!wallet) throw new Error("Phantom 지갑 확장 프로그램을 찾을 수 없습니다.");
  const connect = wallet.features[StandardConnect] as StandardConnectFeature[typeof StandardConnect];
  const messageFeature = wallet.features[SolanaSignMessage] as SolanaSignMessageFeature[typeof SolanaSignMessage];
  const txFeature = wallet.features[SolanaSignTransaction] as SolanaSignTransactionFeature[typeof SolanaSignTransaction] | undefined;
  const {accounts} = await connect.connect();
  const account = accounts.find((candidate) => requiredChain ? candidate.chains.includes(requiredChain) : candidate.chains.some((chain) => chain.startsWith("solana:")));
  if (!account || (requiredChain && !txFeature)) throw new Error(requiredChain ? "Phantom 설정에서 Solana Devnet을 활성화하세요." : "Solana 계정을 찾을 수 없습니다.");
  return {
    address: account.address,
    kind: "extension",
    async signMessage(message) {
      const [signed] = await messageFeature.signMessage({account, message});
      if (signed.signedMessage.length !== message.length || signed.signedMessage.some((byte, i) => byte !== message[i])) throw new Error("지갑 서명 메시지가 서버의 요청과 일치하지 않습니다.");
      return signed.signature;
    },
    async signTransaction(transaction, chain) {
      if (!txFeature || !account.chains.includes(chain)) throw new Error("지갑에서 프로젝트의 Solana 테스트 네트워크를 선택하세요.");
      const [signed] = await txFeature.signTransaction({account, transaction, chain});
      return signed.signedTransaction;
    },
  };
}

type LocalWallet<K extends "temporary" | "imported"> = BrowserWallet & {kind: K; release(): void};

function localWallet<K extends "temporary" | "imported">(
  kind: K,
  publicBytes: Uint8Array,
  privateKey: CryptoKey | null,
  allowedChain?: TestWalletChain,
): LocalWallet<K> {
  async function sign(message: Uint8Array) {
    if (!privateKey) throw new Error("이 탭에서 지갑 키 보관이 끝났습니다.");
    return new Uint8Array(await crypto.subtle.sign("Ed25519", privateKey, Uint8Array.from(message)));
  }

  return {
    address: bs58.encode(publicBytes),
    kind,
    signMessage: sign,
    async signTransaction(transaction, chain) {
      if (allowedChain && chain !== allowedChain) throw new Error("가져온 지갑의 테스트 네트워크와 거래의 네트워크가 다릅니다.");
      if (transaction.length <= 65 || transaction[0] !== 1) throw new Error("브라우저 지갑은 단일 서명 테스트 거래를 지원합니다.");
      const bytes = Uint8Array.from(transaction);
      bytes.set(await sign(bytes.subarray(65)), 1);
      return bytes;
    },
    release() {
      privateKey = null;
    },
  };
}

export async function temporaryWallet(): Promise<BrowserWallet> {
  const pair = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]) as CryptoKeyPair;
  const publicBytes = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  return localWallet("temporary", publicBytes, pair.privateKey);
}

export type ImportedWallet = LocalWallet<"imported">;

export function testWalletChain(cluster: string): TestWalletChain | null {
  if (cluster === "devnet" && window.isSecureContext) return "solana:devnet";
  const loopback = ["127.0.0.1", "localhost", "[::1]"].includes(window.location.hostname);
  return cluster === "localnet" && loopback ? "solana:localnet" : null;
}

export async function importTestWallet(file: File, chain: TestWalletChain): Promise<ImportedWallet> {
  const invalid = "64바이트 Solana 테스트 키 JSON 파일을 선택하세요.";
  if (file.size > 4096) throw new Error(invalid);

  const input = new Uint8Array(await file.arrayBuffer());
  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder().decode(input));
  } catch {
    throw new Error(invalid);
  } finally {
    input.fill(0);
  }
  if (!Array.isArray(parsed) || parsed.length !== 64 || !parsed.every((byte) => Number.isInteger(byte) && byte >= 0 && byte <= 255)) {
    if (Array.isArray(parsed)) parsed.fill(0);
    throw new Error(invalid);
  }

  const encoded = Uint8Array.from(parsed);
  parsed.fill(0);
  const seed = encoded.slice(0, 32);
  const suppliedPublic = encoded.slice(32);
  encoded.fill(0);
  let pair: CryptoKeyPair;
  let publicBytes: Uint8Array;
  try {
    const {createKeyPairFromPrivateKeyBytes} = await import("@solana/kit");
    pair = await createKeyPairFromPrivateKeyBytes(seed, false);
    publicBytes = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  } catch {
    throw new Error("이 브라우저에서 테스트 키를 확인할 수 없습니다.");
  } finally {
    seed.fill(0);
  }
  if (!publicBytes.every((byte, index) => byte === suppliedPublic[index])) {
    throw new Error("파일의 공개키가 서명 키에서 계산한 주소와 일치하지 않습니다.");
  }
  return localWallet("imported", publicBytes, pair.privateKey, chain);
}

export function base64(bytes: Uint8Array) {
  return btoa(String.fromCharCode(...bytes));
}
