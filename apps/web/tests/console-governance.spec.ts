import {expect, test, type Page} from "@playwright/test";
import {Keypair, PublicKey, SystemProgram, Transaction} from "@solana/web3.js";
import {accounts, generated, getMultisigPda, getProgramConfigPda, getVaultPda} from "@sqds/multisig";
import bs58 from "bs58";
import governance from "../../../demo/fixtures/devnet-governance.json";

const members = Array.from({length: 4}, () => Keypair.generate().publicKey);
const program = new PublicKey(governance.squadsProgram);
const config = getProgramConfigPda({programId: program})[0];
const treasury = Keypair.generate().publicKey;
const blockhash = Keypair.generate().publicKey.toBase58();

async function fillMembers(page: Page, keys: PublicKey[]) {
  for (const [index, key] of keys.entries()) {
    await page.getByRole("textbox", {name: `서명자 ${index + 1}`, exact: true}).fill(key.toBase58());
  }
}

async function openBuilder(page: Page) {
  const organization = {id:"chainproof-demo", name:"시험 조직"};
  await page.route(/\/api\/session(?:\?.*)?$/, route => route.fulfill({json: {
    userId: "operator", organizations: [organization], roles: [], wallets: [], projects: [],
    csrfToken:"test-csrf", permissions:["admin"],
  }}));
  await page.route("**/api/organizations/chainproof-demo/administration", route => route.fulfill({json: {teams:[], members:[], projects:[], roleGrants:[], changes:[], audit:[]}}));
  await page.goto("/operations");
  await page.locator(".operations-multisig > summary").click();
}

test("the multisig form validates distinct keys and requires a Devnet wallet", async ({page}) => {
  await openBuilder(page);
  await expect(page.getByRole("combobox", {name: "필요한 서명 수"})).toHaveValue("2");
  await expect(page.getByRole("spinbutton", {name: "실행 대기 시간 (시간)"})).toHaveValue("24");
  await fillMembers(page, [members[0], members[0], members[1]]);
  const prepare = page.getByRole("button", {name: "Phantom 연결하고 검토"});
  await prepare.click();
  await expect(page.locator(".operations-multisig").getByRole("alert")).toHaveText("서명자마다 다른 지갑 주소를 입력하세요.");
  await fillMembers(page, members.slice(0, 3));
  await page.getByRole("textbox", {name: "서명자 3"}).fill("invalid-address");
  await prepare.click();
  await expect(page.locator(".operations-multisig").getByRole("alert")).toContainText("서명자 3에 유효한 Solana 지갑 공개 주소");
  await fillMembers(page, members.slice(0, 3));
  await prepare.click();
  await expect(page.locator(".operations-multisig").getByRole("alert")).toContainText("Phantom 지갑 확장 프로그램을 찾을 수 없습니다.");
});

test("the wallet signs one reviewed Squads creation and the browser checks the finalized account", async ({page}) => {
  const payer = Keypair.generate();
  const address = payer.publicKey.toBase58();
  const signedTransactions: Transaction[] = [];
  let delivered: Transaction | undefined;
  let vault: string | undefined;
  let signature: string | undefined;
  let checkCount = 0;
  let prompts = 0;
  await page.exposeFunction("signMultisigTestTransaction", (bytes: number[], chain: string) => {
    expect(chain).toBe("solana:devnet");
    const tx = Transaction.from(Buffer.from(bytes));
    expect(tx.instructions).toHaveLength(1);
    expect(tx.instructions[0].programId.equals(program)).toBe(true);
    expect(tx.signatures).toHaveLength(2);
    expect(tx.signatures[0].signature).toBeNull();
    expect(tx.signatures[1].signature).not.toBeNull();
    prompts++;
    if (prompts === 1) throw new Error("User rejected the first signature request");
    tx.partialSign(payer);
    signedTransactions.push(tx);
    return Array.from(tx.serialize());
  });
  await page.addInitScript(({address, publicKey}) => {
    const account = {address, publicKey: Uint8Array.from(publicKey), chains: ["solana:devnet"], features: ["solana:signTransaction"]};
    const wallet = {
      name: "Phantom", version: "1.0.0", chains: account.chains, accounts: [account],
      features: {
        "standard:connect": {version: "1.0.0", connect: async () => ({accounts: [account]})},
        "solana:signMessage": {version: "1.1.0"},
        "solana:signTransaction": {version: "1.0.0", supportedTransactionVersions: ["legacy"], signTransaction: async (
          {transaction, chain}: {transaction: Uint8Array; chain: string},
        ) => {
          const sign = (window as unknown as {signMultisigTestTransaction(bytes: number[], chain: string): Promise<number[]>}).signMultisigTestTransaction;
          return [{signedTransaction: Uint8Array.from(await sign(Array.from(transaction), chain))}];
        }},
      },
    };
    window.addEventListener("wallet-standard:app-ready", event => (event as CustomEvent).detail.register(wallet));
  }, {address, publicKey: Array.from(payer.publicKey.toBytes())});

  await page.route("https://api.devnet.solana.com/**", async route => {
    const {id, method, params} = route.request().postDataJSON();
    const rpc = (result: unknown) => route.fulfill({json: {jsonrpc: "2.0", id, result}, headers: {"access-control-allow-origin": "*"}});
    const account = (data: Buffer, executable = false) => ({context: {slot: 200},
      value: {data: [data.toString("base64"), "base64"], executable, owner: program.toBase58(), lamports: 1_000_000, rentEpoch: 0}});
    switch (method) {
      case "getGenesisHash": return rpc("EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG");
      case "getLatestBlockhash": return rpc({context: {slot: 155}, value: {blockhash, lastValidBlockHeight: 235}});
      case "getAccountInfo": {
        if (params[0] === program.toBase58()) return rpc(account(Buffer.alloc(0), true));
        if (params[0] === config.toBase58()) {
          const [data] = accounts.ProgramConfig.fromArgs({authority: Keypair.generate().publicKey, treasury,
            multisigCreationFee: 1000, reserved: Array(64).fill(0)}).serialize();
          return rpc(account(data));
        }
        expect(delivered).toBeDefined();
        const createKey = delivered!.signatures[1].publicKey;
        const [multisig, bump] = getMultisigPda({createKey, programId: program});
        expect(params).toEqual([multisig.toBase58(), {encoding: "base64", commitment: "finalized", minContextSlot: 200}]);
        const [data] = accounts.Multisig.fromArgs({createKey, configAuthority: SystemProgram.programId, threshold: 3,
          timeLock: 86400, transactionIndex: 0, staleTransactionIndex: 0, rentCollector: null, bump,
          members: members.map(key => ({key, permissions: {mask: 7}})),
        }).serialize();
        return rpc(account(data));
      }
      case "sendTransaction": {
        expect(delivered).toBeUndefined();
        expect(signedTransactions).toHaveLength(1);
        delivered = Transaction.from(Buffer.from(params[0], "base64"));
        expect(delivered.verifySignatures()).toBe(true);
        const [ix] = delivered.instructions;
        const [decoded] = generated.multisigCreateV2Struct.deserialize(ix.data);
        expect(decoded.args).toMatchObject({threshold: 3, timeLock: 86400, configAuthority: null, rentCollector: null});
        expect(decoded.args.members.map(member => [member.key.toBase58(), member.permissions.mask])).toEqual(
          members.map(key => [key.toBase58(), 7]));
        const [multisig] = getMultisigPda({createKey: delivered.signatures[1].publicKey, programId: program});
        expect(ix.keys[2].pubkey.equals(multisig)).toBe(true);
        vault = getVaultPda({multisigPda: multisig, index: 0, programId: program})[0].toBase58();
        signature = bs58.encode(delivered.signature!);
        return rpc(signature);
      }
      case "getSignatureStatuses": {
        expect(params[0]).toEqual([signature]);
        checkCount++;
        // A temporary interruption must retain the existing signature for retry.
        if (checkCount === 1) return route.fulfill({status: 429, headers: {"access-control-allow-origin": "*"}});
        return rpc({context: {slot: 200}, value: [{slot: 200, confirmationStatus: "finalized", confirmations: null, err: null}]});
      }
      default: throw new Error(`Unexpected RPC method ${method}`);
    }
  });

  await openBuilder(page);
  await page.getByRole("button", {name: "서명자 추가"}).click();
  await fillMembers(page, members);
  await page.getByRole("combobox", {name: "필요한 서명 수"}).selectOption("3");
  await page.getByRole("button", {name: "Phantom 연결하고 검토"}).click();
  await expect(page.getByRole("heading", {name: "생성 거래 검토"})).toBeVisible();
  await expect(page.getByText("4명 중 3명 · 24시간")).toBeVisible();
  await expect(page.getByText(/1,000 lamports|1000 lamports/)).toBeVisible();
  expect(prompts).toBe(0);
  const submit = page.getByRole("button", {name: "Phantom으로 서명하고 생성"});
  await submit.click();
  await expect(page.locator(".operations-multisig").getByRole("alert")).toBeVisible();
  expect(delivered).toBeUndefined();
  await submit.click();
  await expect(page.locator(".operations-multisig").getByRole("alert")).toContainText("기존 거래 서명으로 확정 상태");
  await page.getByRole("button", {name: "다시 확인"}).click();
  await expect(page.locator(".operations-multisig").getByRole("status")).toHaveText("Squads 멀티시그 생성 확정");
  await expect(page.getByText(vault!)).toBeVisible();
  await expect(page.getByRole("link", {name: "Devnet 거래 보기"})).toHaveAttribute("href", new RegExp(signature!));
});
