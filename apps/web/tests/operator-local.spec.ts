import {createHash, generateKeyPairSync, randomBytes} from "node:crypto";
import {readFile} from "node:fs/promises";
import {join} from "node:path";
import {address, getAddressEncoder, getProgramDerivedAddress} from "@solana/kit";
import bs58 from "bs58";
import type {components} from "../lib/api.generated";
import {expect, test, type Browser, type Page, type Response} from "@playwright/test";
import {operatorContext, passwords, requireLoopback, rpcOrigin, demoOrganization as organization, type OperatorContext} from "./support/local";

const captureDir = process.env.CHAINPROOF_CAPTURE_DIR;
const paymentSetupDir = process.env.CHAINPROOF_PAYMENT_SETUP_DIR;
const credentialsFile = process.env.CHAINPROOF_DEMO_CREDENTIALS;
const web = process.env.CHAINPROOF_WEB_TEST_URL;

type Operator = "requester" | "approver" | "executor";
type Actor = Operator | "auditor";
type Snapshot = components["schemas"]["ProjectSnapshot"];
type Config = {
  projectId: string;
  cluster: string;
  projectAccount: string;
  program: string;
  rwaMint: string;
};
type Receipt = {
  requestId: string;
  approvalAccount: string;
  signature: string;
  slot: string;
  status: string;
};

test.beforeAll(() => {
  if (!captureDir || !paymentSetupDir || !credentialsFile || !web) {
    throw new Error("Localnet Playwright requires the isolated capture and credentials from deploy/scripts/smoke-local-identity.sh.");
  }
});

async function rpc<T>(method: string, params: unknown[] = []): Promise<T> {
  const response = await fetch(rpcOrigin, {
    method: "POST",
    headers: {"content-type": "application/json"},
    body: JSON.stringify({jsonrpc: "2.0", id: 1, method, params}),
    signal: AbortSignal.timeout(5000),
    redirect: "error",
  });
  const data = await response.json() as {result?: T; error?: unknown};
  if (!response.ok || data.error || data.result === undefined) throw new Error(`Local validator failed ${method}.`);
  return data.result;
}

type CapturedObservation = {
  responseBody: string;
};
type CapturedInstruction = {
  parsed?: {type: string; info: {mint?: string; account?: string}};
};
function capturedRecipient(steps: {observations: CapturedObservation[]}[], mint: string) {
  for (const step of steps) {
    for (const observation of step.observations) {
      const {result} = JSON.parse(observation.responseBody) as {
        result?: {meta?: {err: unknown; innerInstructions?: {instructions: CapturedInstruction[]}[]}};
      };
      if (!result?.meta || result.meta.err) continue;
      for (const group of result.meta.innerInstructions || []) {
        for (const instruction of group.instructions) {
          const parsed = instruction.parsed;
          if (parsed?.type === "mintToChecked" && parsed.info.mint === mint && parsed.info.account) return parsed.info.account;
        }
      }
    }
  }
  throw new Error("Capture must contain a successful issuance to a test recipient.");
}

function endpoints(app: string, config: Config) {
  const base = `/api/organizations/${organization}/projects/${encodeURIComponent(config.projectId)}`;
  return {config: app + base + "/controls/config", authorize: base + "/controls/authorize", receipt: base + "/controls/receipt", audit: app + base + "/audit", snapshot: app + base + "/snapshot?mode=live"};
}

async function selectProject(page: Page, app: string, config: Config, actor: Actor, expectedRoleAddress?: string) {
  await page.getByRole("combobox", {name: "프로젝트", exact: true}).selectOption(config.projectId);
  await page.getByRole("button", {name: "프로젝트 열기"}).click();
  const sessionUrl = new URL("/api/session", app);
  sessionUrl.search = new URLSearchParams({orgId: organization, projectId: config.projectId}).toString();
  const session = await page.request.get(sessionUrl.toString(), {maxRedirects: 0});
  expect(session.status()).toBe(200);
  const {userId} = await session.json() as {userId: string};
  expect(userId).toBe(`${organization}-${actor}`);
  const selected = await page.request.get(endpoints(app, config).config, {maxRedirects: 0});
  expect(selected.status()).toBe(200);
  const runtimeConfig = await selected.json();
  expect(runtimeConfig).toMatchObject({
    cluster: "localnet", projectAccount: config.projectAccount, program: config.program, rwaMint: config.rwaMint,
  });
  if (expectedRoleAddress) expect(runtimeConfig.roles?.[actor]).toBe(expectedRoleAddress);
  return runtimeConfig;
}

async function importOperatorKey(page: Page, directory: string, actor: Actor) {
  const panel = page.getByRole("region", {name: "테스트 키 파일 가져오기"});
  await panel.getByLabel("Solana 테스트 키 JSON").setInputFiles(join(directory, `${actor}.local-keypair.json`));
  const role = {requester: "기안자", approver: "결재자", executor: "집행자", auditor: "감사자"}[actor];
  await expect(panel).toContainText(`Localnet · ${role}`);
  await panel.getByRole("button", {name: "테스트 지갑 연결"}).click();
  await expect(panel).toContainText("현재 프로젝트에 테스트 지갑을 연결했습니다.");
}

function matchesPost(response: Response, path: string) {
  return new URL(response.url()).pathname === path && response.request().method() === "POST";
}

async function submitAndConfirm(page: Page, app: string, config: Config, action: string, approvalId: string, expectedRoleAddress?: string): Promise<Receipt> {
  const paths = endpoints(app, config);
  const authorization = page.waitForResponse((response) => matchesPost(response, paths.authorize), {timeout: 15_000});
  await page.getByRole("button", {name: "지갑 서명 및 제출"}).click();
  const decision = await authorization;
  const authorizationBody = decision.request().postDataJSON();
  expect(authorizationBody).toMatchObject({action, approvalId});
  if (expectedRoleAddress) expect(authorizationBody.address).toBe(expectedRoleAddress);
  expect(decision.status()).toBe(200);
  expect(await decision.json()).toMatchObject({authorized: true, requestId: authorizationBody.requestId});

  const result = await page.waitForResponse((response) => matchesPost(response, paths.receipt)
    && response.status() === 200 && response.request().postDataJSON().requestId === authorizationBody.requestId, {timeout: 50_000});
  const receipt = await result.json() as Receipt;
  expect(receipt).toMatchObject({requestId: authorizationBody.requestId, status: "succeeded", signature: result.request().postDataJSON().signature});
  expect(receipt.slot).toMatch(/^\d+$/);
  expect(receipt.approvalAccount).toMatch(/^[1-9A-HJ-NP-Za-km-z]{32,44}$/);
  await expect(page.getByText(/확정 거래를 검증했습니다\. 슬롯/)).toBeVisible();
  const statuses = await rpc<{value: [{confirmationStatus: string; err: unknown} | null]}>("getSignatureStatuses", [[receipt.signature], {searchTransactionHistory: true}]);
  expect(statuses.value[0]).toMatchObject({confirmationStatus: "finalized", err: null});
  return receipt;
}

test("local validator issuance is proposed, independently approved and finalized from the browser", async ({browser}) => {
  test.setTimeout(150_000);
  const directory = captureDir!;
  const app = requireLoopback(web!);
  const {project: config} = JSON.parse(await readFile(join(directory, "live.json"), "utf8")) as {project: Config};
  expect(config.cluster).toBe("localnet");
  const newAccounts = await readFile(join(directory, "accounts.json"), "utf8").catch((error: NodeJS.ErrnoException) => {
    if (error.code !== "ENOENT") throw error;
    return null;
  });
  const recipient = newAccounts
    ? (JSON.parse(newAccounts) as {issuerRecipient: string}).issuerRecipient
    : capturedRecipient((JSON.parse(await readFile(join(directory, "replay.json"), "utf8")) as {
        steps: {observations: CapturedObservation[]}[];
      }).steps, config.rwaMint);
  expect(recipient).toMatch(/^[1-9A-HJ-NP-Za-km-z]{32,44}$/);
  const password = await passwords(credentialsFile!);

  const approvalId = randomBytes(32).toString("hex");
  const documentHash = createHash("sha256").update("ChainProof Localnet browser issuance smoke " + approvalId).digest("hex");
  const initial = await rpc<{value: {amount: string}}>("getTokenAccountBalance", [recipient, {commitment: "finalized"}]);
  const confirmedSlot = await rpc<number>("getSlot", [{commitment: "confirmed"}]);
  const expiry = String(confirmedSlot + 900);
  const requester = await operatorContext(browser, app, "requester", password("requester"));
  let approver: OperatorContext | undefined;

  try {
    await selectProject(requester.page, app, config, "requester");
    await importOperatorKey(requester.page, directory, "requester");
    await requester.page.getByRole("combobox", {name: "작업", exact: true}).selectOption("propose_issuance");
    await expect(requester.page.getByRole("option", {name: "발행 결재"})).toHaveCount(0);
    await requester.page.getByLabel("승인 ID", {exact: true}).fill(approvalId);
    await requester.page.getByLabel("최소 단위 수량", {exact: true}).fill("1");
    await requester.page.getByLabel("수취 토큰 계정", {exact: true}).fill(recipient);
    await requester.page.getByLabel("만료 슬롯", {exact: true}).fill(expiry);
    await requester.page.getByLabel("근거 문서 해시", {exact: true}).fill(documentHash);
    const proposal = await submitAndConfirm(requester.page, app, config, "propose_issuance", approvalId);

    approver = await operatorContext(browser, app, "approver", password("approver"));
    await selectProject(approver.page, app, config, "approver");
    await importOperatorKey(approver.page, directory, "approver");
    await approver.page.getByRole("combobox", {name: "작업", exact: true}).selectOption("approve_issuance");
    await expect(approver.page.getByRole("option", {name: "발행 기안"})).toHaveCount(0);
    await approver.page.getByLabel("승인 ID", {exact: true}).fill(approvalId);
    const approval = await submitAndConfirm(approver.page, app, config, "approve_issuance", approvalId);

    await requester.page.getByRole("combobox", {name: "작업", exact: true}).selectOption("issue");
    await requester.page.getByLabel("승인 ID", {exact: true}).fill(approvalId);
    await requester.page.getByLabel("최소 단위 수량", {exact: true}).fill("1");
    await requester.page.getByLabel("수취 토큰 계정", {exact: true}).fill(recipient);
    const issuance = await submitAndConfirm(requester.page, app, config, "issue", approvalId);

    expect(approval.approvalAccount).toBe(proposal.approvalAccount);
    expect(issuance.approvalAccount).toBe(proposal.approvalAccount);
    expect(BigInt(approval.slot)).toBeGreaterThan(BigInt(proposal.slot));
    expect(BigInt(issuance.slot)).toBeGreaterThan(BigInt(approval.slot));
    const final = await rpc<{value: {amount: string}}>("getTokenAccountBalance", [recipient, {commitment: "finalized"}]);
    expect(BigInt(final.value.amount)).toBe(BigInt(initial.value.amount) + 1n);
    await test.info().attach("localnet-issuance-receipts", {
      body: JSON.stringify({approvalId, recipient, proposal, approval, issuance, before: initial.value.amount, after: final.value.amount}, null, 2),
      contentType: "application/json",
    });
  } finally {
    await approver?.context.close();
    await requester.context.close();
  }
});

type Invoice = {
  projectId: string;
  paymentId: string;
  categoryId: string;
  recipientAccount: string;
  mint: string;
  amountRaw: string;
  documentHash: string;
  version: number;
};
type PaymentConfig = Config & {
  paymentMint: string;
  paymentDecimals: number;
  paymentDelaySlots: number;
  vaultAccount: string;
  categories: {categoryId: string; cap: number | string; recipients: string[]}[];
};

async function balanceRecord(tokenAccount: string) {
  const data = await rpc<{value: {amount: string; decimals: number}}>("getTokenAccountBalance", [tokenAccount, {commitment: "finalized"}]);
  return data.value;
}

async function openLocalActors(browser: Browser, app: string, config: Config, directory: string) {
  const password = await passwords(credentialsFile!);
  const contexts: OperatorContext[] = [];
  return {
    async open(actor: Actor, loadKey = true) {
      const context = await operatorContext(browser, app, actor, password(actor));
      contexts.push(context);
      await selectProject(context.page, app, config, actor);
      if (loadKey) await importOperatorKey(context.page, directory, actor);
      return context.page;
    },
    close: () => Promise.all(contexts.map(({context}) => context.close())),
  };
}

test("fresh Localnet installation payment settles and reconciles from the browser", async ({browser}) => {
  test.setTimeout(180_000);
  const directory = paymentSetupDir!;
  const app = requireLoopback(web!);
  const {project: config, invoices} = JSON.parse(await readFile(join(directory, "live.json"), "utf8")) as {project: PaymentConfig; invoices: Invoice[]};
  const accounts = JSON.parse(await readFile(join(directory, "accounts.json"), "utf8")) as {project: string} & Record<Actor, string>;
  expect(config.cluster).toBe("localnet");
  expect(config.projectAccount).toBe(accounts.project);
  expect(new Set([accounts.requester, accounts.approver, accounts.executor, accounts.auditor]).size).toBe(4);
  const invoice = invoices[0];
  if (!invoice) throw new Error("The setup capture has no installation invoice.");
  expect(invoice).toMatchObject({projectId: config.projectId, categoryId: "installation", mint: config.paymentMint});
  expect(invoice.paymentId).toMatch(/^[0-9a-f]{64}$/);
  expect(invoice.documentHash).toMatch(/^[0-9a-f]{64}$/);
  const category = config.categories.find((item) => item.categoryId === invoice.categoryId);
  if (!category) throw new Error("The installation payment category has no policy.");
  expect(category.recipients).toContain(invoice.recipientAccount);
  const categoryCap = BigInt(category.cap);
  const amount = BigInt(invoice.amountRaw);
  expect(amount).toBeGreaterThan(0n);
  expect(amount).toBeLessThanOrEqual(categoryCap);

  const [approvalAccount] = await getProgramDerivedAddress({
    programAddress: address(config.program),
    seeds: ["payment", getAddressEncoder().encode(address(config.projectAccount)), Buffer.from(invoice.paymentId, "hex")],
  });
  const previousApproval = await rpc<{value: unknown}>("getAccountInfo", [approvalAccount, {encoding: "base64", commitment: "confirmed"}]);
  if (previousApproval.value !== null) throw new Error("The installation approval already exists. Provision a fresh --setup-only project before running payment smoke.");

  const [vaultBefore, recipientBefore] = await Promise.all([balanceRecord(config.vaultAccount), balanceRecord(invoice.recipientAccount)]);
  expect(vaultBefore.decimals).toBe(config.paymentDecimals);
  expect(recipientBefore.decimals).toBe(config.paymentDecimals);
  expect(recipientBefore.amount).toBe("0");
  const vaultAfter = BigInt(vaultBefore.amount) - amount;
  const recipientAfter = BigInt(recipientBefore.amount) + amount;
  expect(vaultAfter).toBeGreaterThanOrEqual(0n);
  const expiry = String(await rpc<number>("getSlot", [{commitment: "confirmed"}]) + 900);
  const password = await passwords(credentialsFile!);
  const contexts: OperatorContext[] = [];

  async function preparedActor(actor: Actor) {
    const current = await operatorContext(browser, app, actor, password(actor));
    contexts.push(current);
    const runtime = await selectProject(current.page, app, config, actor, accounts[actor]);
    expect(runtime).toMatchObject({paymentMint: config.paymentMint, paymentDecimals: config.paymentDecimals, paymentDelaySlots: config.paymentDelaySlots, vaultAccount: config.vaultAccount});
    if (actor !== "auditor") await importOperatorKey(current.page, directory, actor);
    return current.page;
  }

  try {
    const requester = await preparedActor("requester");
    await requester.getByRole("combobox", {name: "작업", exact: true}).selectOption("propose_payment");
    await expect(requester.getByRole("option", {name: "지급 결재"})).toHaveCount(0);
    await requester.getByLabel("승인 ID", {exact: true}).fill(invoice.paymentId);
    await requester.getByLabel("최소 단위 금액", {exact: true}).fill(invoice.amountRaw);
    await requester.getByRole("combobox", {name: "비용 항목", exact: true}).selectOption(invoice.categoryId);
    await requester.getByRole("combobox", {name: "수취 토큰 계정", exact: true}).selectOption(invoice.recipientAccount);
    await requester.getByLabel("만료 슬롯", {exact: true}).fill(expiry);
    await requester.getByLabel("근거 문서 해시", {exact: true}).fill(invoice.documentHash);
    const proposal = await submitAndConfirm(requester, app, config, "propose_payment", invoice.paymentId, accounts.requester);
    expect(proposal.approvalAccount).toBe(approvalAccount);

    const approver = await preparedActor("approver");
    await approver.getByRole("combobox", {name: "작업", exact: true}).selectOption("approve_payment");
    await expect(approver.getByRole("option", {name: "지급 집행"})).toHaveCount(0);
    await approver.getByLabel("승인 ID", {exact: true}).fill(invoice.paymentId);
    const approval = await submitAndConfirm(approver, app, config, "approve_payment", invoice.paymentId, accounts.approver);
    expect(approval.approvalAccount).toBe(approvalAccount);
    expect(BigInt(approval.slot)).toBeGreaterThan(BigInt(proposal.slot));
    expect(await balanceRecord(config.vaultAccount)).toEqual(vaultBefore);
    expect(await balanceRecord(invoice.recipientAccount)).toEqual(recipientBefore);
    const eligibleSlot = Number(approval.slot) + config.paymentDelaySlots;
    await expect.poll(() => rpc<number>("getSlot", [{commitment: "confirmed"}]), {timeout: 30_000, intervals: [500, 1000]}).toBeGreaterThanOrEqual(eligibleSlot);

    const executor = await preparedActor("executor");
    await executor.getByRole("combobox", {name: "작업", exact: true}).selectOption("pay");
    await expect(executor.getByRole("option", {name: "지급 결재"})).toHaveCount(0);
    await executor.getByLabel("승인 ID", {exact: true}).fill(invoice.paymentId);
    await executor.getByLabel("최소 단위 금액", {exact: true}).fill(invoice.amountRaw);
    await executor.getByLabel("수취 토큰 계정", {exact: true}).fill(invoice.recipientAccount);
    const execution = await submitAndConfirm(executor, app, config, "pay", invoice.paymentId, accounts.executor);
    expect(execution.approvalAccount).toBe(approvalAccount);
    expect(Number(execution.slot)).toBeGreaterThanOrEqual(eligibleSlot);
    expect(BigInt((await balanceRecord(config.vaultAccount)).amount)).toBe(vaultAfter);
    expect(BigInt((await balanceRecord(invoice.recipientAccount)).amount)).toBe(recipientAfter);

    await expect.poll(async () => {
      const response = await executor.request.get(endpoints(app, config).snapshot, {maxRedirects: 0});
      if (response.status() !== 200) return {status: response.status()};
      const state = await response.json() as Snapshot;
      const payment = state.events.find((event) => event.paymentId === invoice.paymentId && event.kind === "payment");
      const spent = state.spendLimits.find((limit) => limit.categoryId === invoice.categoryId);
      return {mode: state.mode, vaultBalance: state.summary.vaultBalance?.amountRaw, finalizedSpend: state.summary.finalizedSpend?.amountRaw,
        finalizedUsed: spent?.finalizedUsed?.amountRaw, remaining: spent?.remaining?.amountRaw, payment};
    }, {timeout: 30_000, intervals: [500, 1000]}).toMatchObject({
      mode: "live", vaultBalance: vaultAfter.toString(), finalizedSpend: invoice.amountRaw,
      finalizedUsed: invoice.amountRaw, remaining: (categoryCap - amount).toString(),
      payment: {
        approvalId: invoice.paymentId, status: "finalized", recipientAccount: invoice.recipientAccount, reconciliation: "matched", categoryId: invoice.categoryId,
        sourceMetadata: {provenance: "localnet_rpc"}, transaction: {signature: execution.signature, slot: execution.slot},
        amount: {amountRaw: invoice.amountRaw, mint: invoice.mint, decimals: config.paymentDecimals},
        evidence: {approvalAccount, invoiceVersion: invoice.version, documentHash: invoice.documentHash, executeAfterSlot: String(eligibleSlot)},
      },
    });

    const audit = await preparedActor("auditor");
    const auditResponse = await audit.request.get(endpoints(app, config).audit, {maxRedirects: 0});
    expect(auditResponse.status()).toBe(200);
    expect((await auditResponse.json()).audit).toEqual(expect.arrayContaining(
      ([["requester", "propose_payment", proposal], ["approver", "approve_payment", approval], ["executor", "pay", execution]] as const).map(([actor, action, receipt]) =>
        expect.objectContaining({action: "control.finalized", actorId: `${organization}-${actor}`, subjectId: receipt.requestId,
          details: expect.objectContaining({action, approvalId: invoice.paymentId, approvalAccount, signature: receipt.signature, succeeded: true}),
        })),
    ));
    await test.info().attach("localnet-payment-receipts", {
      body: JSON.stringify({invoice, approvalAccount, eligibleSlot, proposal, approval, execution, vaultBefore: vaultBefore.amount,
        vaultAfter: vaultAfter.toString(), recipientBefore: recipientBefore.amount, recipientAfter: recipientAfter.toString()}, null, 2),
      contentType: "application/json",
    });
  } finally {
    await Promise.all(contexts.map(({context}) => context.close()));
  }
});

test("the auditor cancels a waiting Localnet payment and a later browser execution leaves the vault intact", async ({browser}) => {
  test.setTimeout(180_000);
  const directory = paymentSetupDir!;
  const app = requireLoopback(web!);
  const {project: config} = JSON.parse(await readFile(join(directory, "live.json"), "utf8")) as {project: PaymentConfig};
  const category = config.categories.find(item => item.categoryId === "metering");
  if (!category) throw new Error("The payment fixture has no metering category.");
  const recipient = category.recipients[0];
  const id = randomBytes(32).toString("hex");
  const expiry = String(await rpc<number>("getSlot", [{commitment: "confirmed"}]) + 900);
  const documentHash = createHash("sha256").update("Localnet cancellation " + id).digest("hex");
  const vault = await balanceRecord(config.vaultAccount);
  const actors = await openLocalActors(browser, app, config, directory);

  try {
    const requester = await actors.open("requester");
    const approver = await actors.open("approver");
    const auditor = await actors.open("auditor");
    const executor = await actors.open("executor");
    const action = (page: Page) => page.getByRole("combobox", {name: "작업", exact: true});
    await action(requester).selectOption("propose_payment");
    await requester.getByLabel("승인 ID", {exact: true}).fill(id);
    await requester.getByLabel("최소 단위 금액", {exact: true}).fill("100");
    await requester.getByRole("combobox", {name: "비용 항목", exact: true}).selectOption(category.categoryId);
    await requester.getByRole("combobox", {name: "수취 토큰 계정", exact: true}).selectOption(recipient);
    await requester.getByLabel("만료 슬롯", {exact: true}).fill(expiry);
    await requester.getByLabel("근거 문서 해시", {exact: true}).fill(documentHash);
    const proposal = await submitAndConfirm(requester, app, config, "propose_payment", id);

    await action(approver).selectOption("approve_payment");
    await approver.getByLabel("승인 ID", {exact: true}).fill(id);
    await action(auditor).selectOption("cancel_payment");
    await auditor.getByLabel("승인 ID", {exact: true}).fill(id);
    const approval = await submitAndConfirm(approver, app, config, "approve_payment", id);
    const eligibleSlot = Number(approval.slot) + config.paymentDelaySlots;
    const snapshot = async () => {
      const response = await auditor.request.get(endpoints(app, config).snapshot);
      expect(response.status()).toBe(200);
      return await response.json() as Snapshot;
    };
    await expect.poll(async () => {
      const state = await snapshot();
      const waiting = state.alerts.find(alert => alert.reasonCode === "execution_wait" && !alert.autoCleared);
      return waiting && state.events.find(event => event.eventId === waiting.eventId)?.approvalId;
    }, {timeout: 12_000}).toBe(id);
    const cancelled = await submitAndConfirm(auditor, app, config, "cancel_payment", id);
    expect(cancelled.approvalAccount).toBe(proposal.approvalAccount);
    expect(Number(cancelled.slot)).toBeLessThan(eligibleSlot);

    await expect.poll(async () => {
      const state = await snapshot();
      return state.events.find(event => event.kind === "cancellation" && event.approvalId === id);
    }, {timeout: 18_000}).toMatchObject({reasonCode: "cancellation_1", transaction: {signature: cancelled.signature}});
    await action(executor).selectOption("pay");
    await executor.getByLabel("승인 ID", {exact: true}).fill(id);
    await executor.getByLabel("최소 단위 금액", {exact: true}).fill("100");
    await executor.getByLabel("수취 토큰 계정", {exact: true}).fill(recipient);
    const attempt = executor.waitForResponse(response =>
      new URL(response.url()).origin === rpcOrigin && response.request().postDataJSON()?.method === "sendTransaction",
    );
    await executor.getByRole("button", {name: "지갑 서명 및 제출"}).click();
    const failure = await (await attempt).json();
    expect(failure.error?.data?.err).toEqual({InstructionError: [0, {Custom: 6003}]});
    await expect(executor.locator(".form-feedback").filter({hasText: "취소된 지급 승인입니다 (6003)."})).toBeVisible();
    expect(await balanceRecord(config.vaultAccount)).toEqual(vault);
  } finally {
    await actors.close();
  }
});

test("a two-person Localnet role update changes the registered signer and the old test key cannot be selected", async ({browser}) => {
  test.setTimeout(180_000);
  const directory = paymentSetupDir!;
  const app = requireLoopback(web!);
  const {project: config} = JSON.parse(await readFile(join(directory, "live.json"), "utf8")) as {project: PaymentConfig};
  const accounts = JSON.parse(await readFile(join(directory, "accounts.json"), "utf8")) as Record<Actor, string>;
  const {publicKey} = generateKeyPairSync("ed25519");
  const replacement = bs58.encode(publicKey.export({type: "spki", format: "der"}).subarray(-32));
  const id = randomBytes(32).toString("hex");
  const expiry = String(await rpc<number>("getSlot", [{commitment: "confirmed"}]) + 900);
  const actors = await openLocalActors(browser, app, config, directory);

  try {
    const requester = await actors.open("requester");
    const approver = await actors.open("approver");
    const previous = await actors.open("executor", false);
    const action = (page: Page) => page.getByRole("combobox", {name: "작업", exact: true});
    await action(requester).selectOption("propose_role_update");
    await requester.getByLabel("승인 ID", {exact: true}).fill(id);
    await requester.getByRole("combobox", {name: "교체할 온체인 역할", exact: true}).selectOption("2");
    await requester.getByLabel("새 지갑 주소", {exact: true}).fill(replacement);
    await requester.getByLabel("만료 슬롯", {exact: true}).fill(expiry);
    const proposal = await submitAndConfirm(requester, app, config, "propose_role_update", id, accounts.requester);
    await action(approver).selectOption("approve_role_update");
    await approver.getByLabel("승인 ID", {exact: true}).fill(id);
    const approval = await submitAndConfirm(approver, app, config, "approve_role_update", id, accounts.approver);
    expect(approval.approvalAccount).toBe(proposal.approvalAccount);
    const eligible = Number(approval.slot) + config.paymentDelaySlots;
    await expect.poll(() => rpc<number>("getSlot", [{commitment: "confirmed"}]), {timeout: 40_000}).toBeGreaterThanOrEqual(eligible);
    await action(requester).selectOption("update_role");
    await requester.getByLabel("승인 ID", {exact: true}).fill(id);
    const updated = await submitAndConfirm(requester, app, config, "update_role", id, accounts.requester);
    expect(Number(updated.slot)).toBeGreaterThanOrEqual(eligible);
    expect(updated.approvalAccount).toBe(proposal.approvalAccount);

    const runtime = await previous.request.get(endpoints(app, config).config);
    expect(runtime.status()).toBe(200);
    expect(await runtime.json()).toMatchObject({roles: {executor: replacement}});
    const keyPanel = previous.getByRole("region", {name: "테스트 키 파일 가져오기"});
    await keyPanel.getByLabel("Solana 테스트 키 JSON").setInputFiles(join(directory, "executor.local-keypair.json"));
    await expect(keyPanel).toContainText("현재 계정에 배정된 온체인 역할의 테스트 키를 선택하세요.");
    await expect(previous.getByRole("button", {name: "지갑 서명 및 제출"})).toBeDisabled();
  } finally {
    await actors.close();
  }
});
