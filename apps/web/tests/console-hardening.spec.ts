import {expect, test} from "@playwright/test";
import type {EventDetail, ProjectSnapshot} from "../lib/model";
import governance from "../../../demo/fixtures/devnet-governance.json";

test("each document enforces a fresh script nonce and limits browser permissions", async ({page}) => {
  const first = await page.goto("/");
  const headers = first!.headers();
  const policy = headers["content-security-policy"];
  const nonce = policy.match(/'nonce-([^']+)'/)?.[1];
  expect(nonce).toBeTruthy();
  expect(policy).toContain("frame-ancestors 'none'");
  expect(policy).toContain("connect-src 'self' https://api.devnet.solana.com");
  expect(policy.split("; ").find(value => value.startsWith("script-src "))).not.toContain("'unsafe-inline'");
  if (process.env.CI) expect(policy).not.toContain("'unsafe-eval'");
  expect(headers["permissions-policy"]).toContain("camera=()");
  expect(headers["permissions-policy"]).toContain("payment=()");
  expect(await page.locator("script").evaluateAll((scripts, expected) => scripts.some(script => (script as HTMLScriptElement).nonce === expected), nonce)).toBe(true);
  await page.route("**/?policy-probe=1", async route => {
    const response = await route.fetch();
    const html = await response.text();
    await route.fulfill({response, body: html.replace("</head>",
      '<script id="policy-probe">window.chainProofCspProbe = true</script></head>')});
  });
  await page.goto("/?policy-probe=1");
  await expect(page.locator("#policy-probe")).toHaveCount(1);
  expect(await page.evaluate(() => "chainProofCspProbe" in window)).toBe(false);
  await page.getByRole("link", {name: /심사위원 체험 시작/}).click();
  await page.getByRole("button", {name: "키 하나가 탈취됐다면"}).click();
  await expect(page.getByText("단독 집행 거부 · 별도 결재 기록 필요")).toBeVisible();
  await expect(page.getByText("단독 집행 승인 · 20,000 TEST-USD 출금")).toBeVisible();
  const second = await page.goto("/governance");
  expect(second!.headers()["content-security-policy"].match(/'nonce-([^']+)'/)?.[1]).not.toBe(nonce);
});

test("approval rows group distinct signers and finalized details survive revisions and heartbeats", async ({page, request}) => {
  const endpoint = "/api/projects/busan-demo";
  const replay = await request.get(endpoint + "/snapshot?mode=replay");
  expect(replay.ok()).toBe(true);
  const fixture = await replay.json() as ProjectSnapshot;
  const signature = (value: string) => ({
    signature: value, slot: "601", instructionIndex: 0, innerInstructionIndex: null,
  });
  const proposer = "GjZnB3wSnK9wKTn2qCsemNW6436uHSE3gLhnNbnG8495";
  const approver = "CxoVQs5oYEHtHRneR5FX69YW3sz5z5WxrgYHg6rBs2jC";
  const exemplar = fixture.events.find(event => event.kind === "approval")!;
  expect(exemplar).toBeTruthy();
  const base: EventDetail = {...exemplar, approvalId: "approval-pair", kind: "approval", categoryId: "installation", finality: "finalized",
    rawTransaction: null, sourceAccount: null, reconciliation: null,
    evidence: {...exemplar.evidence, proposer, approver, invoiceVersion: null, executeAfterSlot: "640",
      proposalTransaction: signature("proposal-sig"), approvalTransaction: signature("approval-sig")}};
  const proposal: EventDetail = {...base, eventId: "proposal", status: "pending", transaction: signature("proposal-sig")};
  const approval: EventDetail = {...base, eventId: "approval", status: "approved", transaction: signature("approval-sig")};
  let revision = 10;
  let slot = 610;
  let snapshots = 0;
  let detailCalls = 0;
  let releaseDetail!: () => void;
  const detailReady = new Promise<void>(resolve => {releaseDetail = resolve;});
  await page.addInitScript(() => {
    class TestStream extends EventTarget {
      close() {}
      onopen: (() => void) | null = null;
      constructor() {
        super();
        (window as unknown as {chainProofStream: EventTarget}).chainProofStream = this;
        queueMicrotask(() => this.onopen?.());
      }
    }
    window.EventSource = TestStream as unknown as typeof EventSource;
  });
  await page.route("**" + endpoint + "/snapshot*", route => {
    snapshots++;
    return route.fulfill({json: {...fixture, cluster: "devnet", mode: "live", revision: String(revision), asOfSlot: String(slot),
      coverage: {...fixture.coverage, complete: true, status: "healthy", lastVerifiedSlot: String(slot)}, events: [proposal, approval],
      programUpgradeAuthority: {status:"upgradable", authority:governance.vault, program:governance.programId, programData:governance.programData, squads: {...governance, proposals: [], proposalsComplete: true}}}});
  });
  await page.route("**" + endpoint + "/events/**", async route => {
    detailCalls++;
    const url = new URL(route.request().url());
    expect(url.pathname).toBe(endpoint + "/events/approval");
    expect([...url.searchParams]).toEqual([["mode", "live"]]);
    await detailReady;
    await route.fulfill({json: {...approval, rawTransaction: {transaction:{signatures:["approval-sig"]}}}});
  });
  async function emit(kind: string, payload: object) {
    await page.evaluate(({kind, payload}) => {
      const stream = (window as unknown as {chainProofStream: EventTarget}).chainProofStream;
      stream.dispatchEvent(new MessageEvent(kind, {data: JSON.stringify(payload)}));
    }, {kind, payload});
  }
  await page.goto("/#flow");
  const row = page.locator(".event-panel").getByRole("row", {name: /설치비 승인/});
  await expect(row).toHaveCount(1);
  await expect(row.getByText("실행 대기", {exact: true})).toBeVisible();
  await expect(row.getByText("확정", {exact: true})).toBeVisible();
  await expect(row.getByTitle(proposer)).toBeVisible();
  await expect(row.getByTitle(approver)).toBeVisible();

  await row.getByRole("button", {name: "설치비 승인 상세 보기"}).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("원본 거래를 조회하는 중입니다.")).toBeVisible();
  await expect.poll(() => detailCalls).toBe(1);
  revision = 11;
  slot = 615;
  await emit("revision", {revision:"11"});
  await emit("revision", {revision:"11"});
  await expect(page.locator(".network-slot code")).toHaveText("615");
  const loaded = snapshots;
  await emit("heartbeat", {revision:"11", lastVerifiedSlot:"618", lastRpcSuccessAt:"2026-11-24T13:24:00Z"});
  await expect(page.locator(".network-slot code")).toHaveText("618");
  expect(snapshots).toBe(loaded);
  expect(detailCalls).toBe(1);

  releaseDetail();
  await dialog.getByText("거래 원본 JSON", {exact: true}).click();
  await expect(dialog.locator("pre")).toContainText("approval-sig");
  await expect(dialog.getByText("해당 없음", {exact:true})).toHaveCount(3);
  await expect(dialog.getByText("원본 거래를 조회하는 중입니다.")).toHaveCount(0);
  await dialog.getByRole("button", {name:"상세 닫기"}).click();
  await row.getByRole("button", {name: "설치비 승인 상세 보기"}).click();
  expect(detailCalls).toBe(1);
  await dialog.getByRole("button", {name:"상세 닫기"}).click();

  await page.getByRole("button", {name:"감사 증빙", exact:true}).click();
  await expect(page.getByText("Squads Vault가 업그레이드 권한 보유")).toBeVisible();
  await expect(page.getByText(governance.vault, {exact:true})).toBeVisible();
  await expect(page.getByText("2-of-3", {exact:true})).toBeVisible();
  await expect(page.getByText("24시간", {exact:true})).toBeVisible();
  const activity = page.locator(".event-panel").getByRole("row", {name:/설치비 승인/});
  await page.setViewportSize({width:390,height:844});
  await activity.scrollIntoViewIfNeeded();
  const top = await page.getByRole("banner").boundingBox();
  expect(top?.y).toBe(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  await expect(activity.getByRole("button", {name:"설치비 승인 상세 보기"})).toBeVisible();
  await expect(activity.getByText(/가상 관측 기록|Devnet/).first()).toBeVisible();
});

test("the ledger summary and the evidence document fit narrow and desktop layouts", async ({page}) => {
  for (const width of [320, 768, 1440]) {
    await page.setViewportSize({width, height: 850});
    await page.goto("/");
    await expect(page.getByRole("heading", {name: "모니터링"})).toBeVisible();
    const ledger = page.getByRole("region", {name: "사업 금고 핵심 지표"});
    await expect(ledger.getByText("확정 집행액")).toBeVisible();
    await expect(ledger.getByText(/15,000 TEST-USD/)).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(width);
    if (width <= 920) {
      await page.getByRole("button", {name: "메뉴 열기"}).click();
      await page.getByRole("button", {name: "감사 증빙", exact: true}).click();
    } else {
      await page.getByRole("button", {name: "감사 증빙", exact: true}).click();
    }
    const evidence = page.getByRole("article", {name: "감사 기록"});
    await expect(evidence.getByRole("heading", {name: "기록 기준"})).toBeVisible();
    await expect(evidence.getByRole("button", {name: "evidence.json"})).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(width);
  }
});

test("the public governance view shows the current policy and the cancellation drawer links its closure", async ({page, request}) => {
  const response = await request.get("/api/projects/busan-demo/snapshot?mode=replay");
  const fixture = await response.json() as ProjectSnapshot;
  const event = fixture.events.find(item => item.kind === "approval")!;
  const closing = {signature: "3ZUeFZzygCLp4AyyVA9fkyxWg3DMfXrvTbnj7ie5emcyTM76xWPS6SMnrYcKp2A1E2bo2TsapMfr9wAGorrx3uvH", slot: "525827202", instructionIndex: 0, innerInstructionIndex: null};
  await page.route("**/api/projects/busan-demo/snapshot*", route => route.fulfill({json: {
    ...fixture, mode:"live", cluster:"devnet", provenance:"devnet_rpc",
    events:fixture.events.map(event => ({...event, sourceMetadata:{...event.sourceMetadata, provenance:"devnet_rpc"}})), programUpgradeAuthority: {
      status:"upgradable", authority:governance.vault, program:governance.programId, programData:governance.programData,
      squads: {...governance, threshold:3, timeLockSeconds:1800, proposalsComplete:true,
        proposals:[{address:governance.vault,index:"7",status:"approved"}]},
    },
    alerts:[{alertId:"cancelled-wait", eventId:event.eventId, reasonCode:"execution_wait", source:"on_chain",
      reviewStatus:"open", occurredAt:event.observedAt, kind:"waiting", autoCleared:true, cancellationTransaction:closing}],
  }}));
  await page.route("**/api/projects/busan-demo/events/**", route => route.fulfill({json:{...event, sourceMetadata:{...event.sourceMetadata, provenance:"devnet_rpc"}}}));
  await page.goto("/governance");
  await expect(page.getByRole("heading", {name:"업그레이드 거버넌스"})).toBeVisible();
  await expect(page.getByText("3-of-3", {exact:true})).toBeVisible();
  await expect(page.getByText("30분",{exact:true})).toBeVisible();
  await expect(page.getByRole("link", {name:"제안 7"})).toBeVisible();
  await expect(page.getByText("멀티시그 만들기", {exact:true})).toHaveCount(0);
  await page.goto("/#alerts");
  const trigger = page.getByRole("button",{name:/실행 대기 지급.*감사 취소로 종결/});
  await trigger.click();
  const dialog=page.getByRole("dialog");
  await expect(dialog.getByText("감사 취소로 종결")).toBeVisible();
  await expect(dialog.getByRole("link", {name:"감사 취소 거래"})).toHaveAttribute("href",new RegExp(closing.signature));
  await expect(dialog).toHaveAttribute("aria-modal", "true");
  await expect(page).toHaveURL(/#alerts$/);
  for (let index = 0; index < 12; index++) {
    await page.keyboard.press("Tab");
    expect(await page.evaluate(() => Boolean(document.activeElement?.closest("dialog")))).toBe(true);
  }
  await page.keyboard.press("Escape");
  await expect(trigger).toBeFocused();
  await expect(page).toHaveURL(/#alerts$/);
});

test("chart ranges stay on the flow view and rejection details name the attempted signer", async ({page, request}) => {
  const origin = "/api/projects/busan-demo";
  const fixture = await (await request.get(origin + "/snapshot?mode=replay")).json() as ProjectSnapshot;
  const requester = "4Ak8iDnVjKryXmzrq1nfkVjr1j5RhiJQKPEi6Bt5s4qW";
  const approved = fixture.events.find(item => item.kind === "approval")!;
  const transaction = {...approved.transaction!, signature: "2QqBCnERRMbGG6B5V3zGNPtQaQ5d4e4monJU26BMPbt4PTigmVojCQ3Ca2V4pwArNHxVTXoHo5C7XsFm7KHf7pGy", instructionIndex:0, innerInstructionIndex:null};
  const event = {...approved, eventId:"self-attempt", kind:"payment", finality:"finalized", status:"rejected", reasonCode:"self_approval", amount:null, transaction};
  const rawTransaction = {result:{transaction:{message:{
    instructions:[{programId:fixture.programs[0].address,accounts:["project","approval",requester]}],
    accountKeys:[{pubkey:requester, signer:true}],
  }},meta:{err:{InstructionError:[0,{Custom:6001}]}}}};
  const alert = {alertId:"self-alert", reasonCode:"self_approval", reviewStatus:"open", eventId:event.eventId, occurredAt:event.observedAt, kind:"rejection"};
  const requestedRanges: boolean[] = [];
  await page.route("**" + origin + "/snapshot*", route => {
    const params = new URL(route.request().url()).searchParams;
    const filtered = params.has("from");
    requestedRanges.push(filtered);
    return route.fulfill({json:{...fixture, mode:"live", cluster:"devnet",
      events: [...fixture.events, event], alerts:filtered ? [] : [alert]}});
  });
  await page.route("**" + origin + "/events/self-attempt*", route => route.fulfill({json:{...event,rawTransaction}}));
  await page.setViewportSize({width:800,height:850});
  await page.goto("/");
  const navToggle = page.getByRole("button",{name:"메뉴 열기"});
  await expect(navToggle).toBeVisible();
  const chart = page.getByRole("button", {name:/거래 보기\. 입금 20,000,/});
  await chart.hover();
  await expect(page.getByRole("tooltip")).toContainText("1건");
  await expect(page.getByRole("tooltip")).toContainText("20,000");
  await chart.click();
  await expect(page.getByText("현재 잔액",{exact:true})).toBeVisible();
  expect(requestedRanges.at(-1)).toBe(true);
  await navToggle.click();
  await page.getByRole("button",{name:/^경보 검토/}).click();
  await expect(page.getByRole("heading",{name:"경보 목록"})).toBeVisible();
  expect(requestedRanges.at(-1)).toBe(false);
  const attempt = page.getByRole("button",{name:/자기 결재/});
  await attempt.click();
  const dialog = page.getByRole("dialog",{name:"자기 결재"});
  await expect(dialog.getByRole("region",{name:"거부 판정"})).toContainText("오류 코드 6001");
  await expect(dialog.getByRole("region",{name:"거부 판정"})).toContainText("금고·한도 변화 없음");
  await expect(dialog.getByRole("region",{name:"거부 판정"})).toContainText(requester);
  await expect(dialog.getByText("self_approval",{exact:true})).toHaveCount(0);
  await expect(page).toHaveURL(/#alerts$/);
  await page.keyboard.press("Escape");
  await expect(attempt).toBeFocused();
});
