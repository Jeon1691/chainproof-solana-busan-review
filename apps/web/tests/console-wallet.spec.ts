import {generateKeyPairSync, sign, verify} from "node:crypto";
import {expect, test} from "@playwright/test";
import bs58 from "bs58";

test("the Wallet Standard adapter sends the exact signed challenge and handles an unavailable extension", async ({page}) => {
  const {publicKey, privateKey} = generateKeyPairSync("ed25519");
  const publicBytes = publicKey.export({type: "spki", format: "der"}).subarray(-32);
  const address = bs58.encode(publicBytes);
  const org = {id: "chainproof-demo", name: "체험 조직"};
  const message = "localhost wants you to sign in with your Solana account:\n\nPlaywright extension adapter test";
  let linked = false;
  await page.route(/\/api\/session(?:\?.*)?$/, route => route.fulfill({json: {
    userId: "test-viewer", organizations: [org], roles: ["viewer"], permissions: ["view"], csrfToken: "test-csrf",
    wallets: linked ? [address] : [], projects: ["busan-demo"],
  }}));
  await page.route("**/api/wallets/challenge", route => {
    expect(route.request().postDataJSON()).toMatchObject({orgId: org.id, address});
    return route.fulfill({json: {challengeId: "extension-adapter-test", message}});
  });
  await page.route("**/api/wallets/link", route => {
    const body = route.request().postDataJSON();
    expect(body.challengeId).toBe("extension-adapter-test");
    expect(verify(null, Buffer.from(message), publicKey, Buffer.from(body.signature, "base64"))).toBe(true);
    linked = true;
    return route.fulfill({status: 204});
  });

  await page.goto("/operations");
  await page.getByRole("banner").getByRole("button", {name: "계정 및 지갑"}).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", {name: "Phantom 연결"}).click();
  await expect(dialog.getByText("Phantom 지갑 확장 프로그램을 찾을 수 없습니다.")).toBeVisible();

  await page.exposeFunction("signWalletTestMessage", (bytes: number[]) => Array.from(sign(null, Buffer.from(bytes), privateKey)));
  await page.addInitScript(({address, publicBytes}) => {
    const account = {address, publicKey: Uint8Array.from(publicBytes), chains: ["solana:devnet"], features: ["solana:signMessage"]};
    const wallet = {
      name: "Phantom", version: "1.0.0", chains: account.chains, accounts: [account],
      features: {
        "standard:connect": {version: "1.0.0", connect: async () => ({accounts: [account]})},
        "solana:signMessage": {version: "1.1.0", signMessage: async ({message}: {message: Uint8Array}) => {
          const signer = (window as unknown as {signWalletTestMessage(bytes: number[]): Promise<number[]>}).signWalletTestMessage;
          return [{signedMessage: message, signature: Uint8Array.from(await signer(Array.from(message)))}];
        }},
      },
    };
    window.addEventListener("wallet-standard:app-ready", event => {
      const detail = (event as CustomEvent<{register(value: unknown): void}>).detail;
      detail.register(wallet);
    });
  }, {address, publicBytes: Array.from(publicBytes)});

  await page.reload();
  await page.getByRole("banner").getByRole("button", {name: "계정 및 지갑"}).click();
  await dialog.getByRole("button", {name: "Phantom 연결"}).click();
  await expect(dialog.getByText("SIWS 서명을 확인하고 지갑을 연결했습니다.")).toBeVisible();
  await expect(dialog.getByText("사용 중", {exact: true})).toBeVisible();
});
