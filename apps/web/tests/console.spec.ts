import {createHash, verify, createPublicKey, generateKeyPairSync} from "node:crypto";
import {readFile} from "node:fs/promises";
import {test, expect} from "@playwright/test";
import bs58 from "bs58";

test("same replay position drives balances, limits, flow, source and evidence", async ({page}) => {
  const initial = page.waitForResponse((response) => new URL(response.url()).pathname === "/api/projects/busan-demo/snapshot");
  await page.goto("/");
  const initialResponse = await initial;
  expect(new URL(initialResponse.url()).search).toBe("");
  const fixture = await initialResponse.json();
  await expect(page.getByRole("heading", {name: "모니터링"})).toBeVisible();
  await expect(page.getByText("확정 집행액", {exact: true}).locator("../..")).toContainText("15,000");
  await expect(page.getByText("금고 잔액", {exact: true}).locator("../..")).toContainText("5,000");
  const stepRequest = page.waitForRequest((request) => new URL(request.url()).searchParams.get("replayStep") === "2");
  await page.getByRole("combobox", {name: "재생 위치"}).selectOption("2");
  expect(new URL((await stepRequest).url()).searchParams.get("scenarioId")).toBe(fixture.scenarioId);
  await expect(page.getByText("확정 집행액", {exact: true}).locator("../..")).toContainText("12,000");
  await expect(page.getByText("금고 잔액", {exact: true}).locator("../..")).toContainText("8,000");
  await expect(page.getByRole("row", {name: /계측비/})).toContainText("3,000");
  await page.getByRole("button", {name: "자금흐름", exact: true}).first().click();
  await expect(page.getByRole("heading", {name: "사업비 흐름"})).toBeVisible();
  await expect(page.getByText("확인 중 출금", {exact: true}).locator("..")).toContainText("3,000");
  await page.getByRole("combobox", {name: "재생 위치"}).selectOption("4");
  await expect(page.getByText("확정 잔액", {exact: true}).locator("..")).toContainText("5,000");
  await page.getByRole("button", {name: /경보 검토/}).click();
  await page.getByRole("button", {name: /항목 한도 초과/}).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("500");
  await expect(dialog).toContainText("가상 관측 기록");
  await expect(dialog).toContainText("3,000 / 3,000 / 0 TEST-USD");
  await dialog.getByText("거래 원본 JSON", {exact: true}).click();
  await expect(dialog.locator("pre")).toContainText("InstructionError");
  await expect(dialog.getByRole("link")).toHaveCount(0);
  await dialog.getByRole("button", {name: "상세 닫기"}).click();
  await page.getByRole("button", {name: "감사 증빙", exact: true}).click();
  const first = page.waitForEvent("download");
  await page.getByRole("button", {name: "evidence.json"}).click();
  const file = await first;
  const bytes = await readFile((await file.path())!);
  const record = JSON.parse(bytes.toString());
  expect(record).toHaveProperty("rulesVersion");
  expect(JSON.stringify(record)).toContain("category_cap_exceeded");
  const second = page.waitForEvent("download");
  await page.getByRole("button", {name: "evidence.json"}).click();
  const repeat = await readFile((await (await second).path())!);
  expect(createHash("sha256").update(bytes).digest("hex")).toBe(createHash("sha256").update(repeat).digest("hex"));
});

test("mobile navigation retains public read-only boundaries", async ({page}) => {
  await page.setViewportSize({width: 390, height: 844});
  await page.goto("/");
  await expect(page.getByText("금고 잔액", {exact: true})).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  await page.getByRole("button", {name: "메뉴 열기"}).click();
  await page.getByRole("button", {name: "발행 통제"}).click();
  await expect(page.getByRole("heading", {name: "발행 승인 및 실행 내역"})).toBeVisible();
  await expect(page.getByRole("row", {name: /RWA 토큰 발행.*1,000/})).toHaveCount(2);
  await page.getByRole("button", {name: "운영자 로그인"}).click();
  await expect(page.getByRole("link", {name: "기관 계정으로 로그인"})).toHaveAttribute("href", /\/auth\/login\?orgId=/);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("flow direction animates while a global pause and reduced motion keep replay interactive", async ({page}) => {
  await page.goto("/");
  await page.getByRole("combobox", {name: "재생 위치"}).selectOption("2");
  await page.getByRole("navigation", {name: "콘솔 메뉴"}).getByRole("button", {name: "자금흐름", exact: true}).click();
  await expect(page.getByRole("heading", {name: "사업비 흐름"})).toBeVisible();
  const pending = page.locator('.edge-line[data-status="pending"]');
  const runner = pending.locator(".flow-runner");
  await expect(runner).toHaveCSS("animation-name", "flow-advance");
  const offset = await runner.evaluate(node => getComputedStyle(node).strokeDashoffset);
  await expect.poll(() => runner.evaluate(node => getComputedStyle(node).strokeDashoffset)).not.toBe(offset);

  const pause = page.locator(".motion-toggle");
  await expect(pause).toHaveAccessibleName("화면 애니메이션 일시 정지");
  await pause.press("Space");
  await expect(pause).toHaveAttribute("aria-pressed", "true");
  await expect(pause).toHaveAccessibleName("화면 애니메이션 재생");
  await expect(runner).toBeHidden();
  await expect(pending.locator(".flow-arrow")).toBeVisible();
  await page.getByRole("combobox", {name: "재생 위치"}).selectOption("3");
  await expect(page.locator('.edge-line[data-status="pending"]')).toHaveCount(0);
  await expect(page.getByText("확정 잔액", {exact: true}).locator("..")).toContainText("5,000");

  const finalized = page.locator('.edge-line[data-status="finalized"] .flow-runner').first();
  await pause.press("Space");
  await expect(finalized).toBeVisible();
  await page.emulateMedia({reducedMotion: "reduce"});
  await expect(finalized).toBeHidden();
  await expect(page.locator(".flow-arrow").first()).toBeVisible();
  await page.setViewportSize({width: 320, height: 844});
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
});

test("SIWS signs the exact server challenge with an in-memory devnet key", async ({page}) => {
  const org = {id: "chainproof-demo", name: "체험 조직"};
  const message = "localhost wants you to sign in with your Solana account:\n\nChainProof devnet wallet link\nNonce: e2e-0934";
  let address = "";
  let linked = false;
  await page.route(/\/api\/session(?:\?.*)?$/, (route) => route.fulfill({
    json: {userId: "test-auditor", organizations: [org], csrfToken: "test-csrf", roles: ["auditor"], permissions: ["review"], wallets: linked ? [address] : []},
  }));
  await page.route("**/api/wallets/challenge", async (route) => {
    expect(route.request().headers()["x-csrf-token"]).toBe("test-csrf");
    const body = route.request().postDataJSON();
    expect(body.orgId).toBe(org.id);
    address = body.address;
    await route.fulfill({json: {challengeId: "one-time-test", message, expiresAt: "2030-01-01T00:00:00Z"}});
  });
  await page.route("**/api/wallets/link", async (route) => {
    expect(route.request().headers()["x-csrf-token"]).toBe("test-csrf");
    const body = route.request().postDataJSON();
    expect(body.challengeId).toBe("one-time-test");
    const publicKey = createPublicKey({format: "der", type: "spki", key: Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), Buffer.from(bs58.decode(address))])});
    expect(verify(null, Buffer.from(message), publicKey, Buffer.from(body.signature, "base64"))).toBe(true);
    linked = true;
    await route.fulfill({status: 204});
  });
  await page.goto("/operations");
  await page.getByRole("button", {name: "계정 및 지갑"}).click();
  await page.getByRole("button", {name: "임시 테스트 지갑"}).click();
  await expect(page.getByText("SIWS 서명을 확인하고 지갑을 연결했습니다.")).toBeVisible();
  await expect(page.getByText("사용 중", {exact: true})).toBeVisible();
});

test("scoped SSE refreshes the same snapshot and preserves reconciliation during review", async ({page}) => {
  const org = {id: "chainproof-demo", name: "체험 조직"};
  const initialPath = "/api/projects/busan-demo/snapshot?mode=replay";
  const getReplay = await page.request.get(initialPath);
  expect(getReplay.ok()).toBe(true);
  const data = await getReplay.json();
  const alert = data.alerts.find((item: {reasonCode: string}) => item.reasonCode === "category_cap_exceeded");
  const scopedPath = "/api/organizations/chainproof-demo/projects/busan-demo";
  const statuses: string[] = [];
  let reads = 0;
  let connections = 0;
  const text = "한도 근거와 금고 잔액 확인";
  await page.route(/\/api\/session(?:\?.*)?$/, (route) => {
    const params = new URL(route.request().url()).searchParams;
    return route.fulfill({json: {
      userId: "test-auditor", organizations: [org], csrfToken: "test-csrf", roles: ["auditor"], wallets: [],
      projects: params.has("orgId") ? ["busan-demo"] : [],
      permissions: params.has("projectId") ? ["audit", "review", "view"] : [],
    }});
  });
  await page.route("**" + scopedPath + "/audit", (route) => route.fulfill({json: {audit: []}}));
  await page.route("**" + scopedPath + "/controls/config", (route) => route.fulfill({json: {cluster: "devnet", categories: [], roles: null}}));
  await page.route(new RegExp(scopedPath + "/snapshot(?:\\?mode=live)?$"), (route) => {
    reads++;
    return route.fulfill({json: {
      ...data, mode: "live", revision: String(statuses.length + 10), coverage: {...data.coverage, status: "healthy"},
      alerts: data.alerts.map((item: {alertId: string}) => item.alertId === alert.alertId && statuses.length ? {
        ...item, reviewStatus: statuses.at(-1), reviewReason: text, reviewedAt: "2026-11-24T08:02:00Z",
      } : item),
    }});
  });
  await page.route("**" + scopedPath + "/stream", (route) => {
    connections++;
    return route.fulfill({contentType: "text/event-stream", body: 'retry: 80\nevent: revision\ndata: {"projectId":"busan-demo","revision":"10"}\n\n'});
  });
  await page.route("**" + scopedPath + "/events/**", (route) => {
    const entry = data.events.find((event: {eventId: string}) => event.eventId === alert.eventId);
    return route.fulfill({json: entry});
  });
  await page.route("**" + scopedPath + "/alerts/**/reviews", async (route) => {
    expect(route.request().headers()["x-csrf-token"]).toBe("test-csrf");
    const body = route.request().postDataJSON();
    expect(body.status).toBe(statuses.length ? "resolved" : "in_review");
    expect(body.reason).toBe(text);
    statuses.push(body.status);
    await route.fulfill({json: {alertId: alert.alertId, status: body.status, reviewedAt: "2026-11-24T08:02:00Z", reason: text}});
  });
  await page.goto("/operations");
  await page.getByRole("button", {name: "프로젝트 열기"}).click();
  await page.getByRole("button", {name: "모니터링", exact: true}).click();
  await expect(page.getByText("금고 잔액", {exact: true}).locator("../..")).toContainText("5,000");
  await expect.poll(() => connections).toBeGreaterThan(1);
  await expect.poll(() => reads).toBeGreaterThan(1);
  await page.getByRole("button", {name: /항목 한도 초과/}).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox", {name: "검토 사유"}).fill(text);
  await dialog.getByRole("button", {name: "검토 기록 저장"}).click();
  await expect(dialog.getByRole("textbox", {name: "변경할 상태"})).toHaveValue("해결");
  await expect(dialog).toContainText(text);
  await dialog.getByRole("textbox", {name: "검토 사유"}).fill(text);
  await dialog.getByRole("button", {name: "검토 기록 저장"}).click();
  await expect(dialog.getByRole("button", {name: "검토 기록 저장"})).toHaveCount(0);
  await expect(dialog).toContainText("3,000 / 3,000 / 0 TEST-USD");
  expect(statuses).toEqual(["in_review", "resolved"]);
});

test("test key imports locally, links only with a signature, and clears when the project changes", async ({page}) => {
  const {privateKey, publicKey} = generateKeyPairSync("ed25519");
  const seed = privateKey.export({format: "der", type: "pkcs8"}).subarray(-32);
  const publicBytes = publicKey.export({format: "der", type: "spki"}).subarray(-32);
  const address = bs58.encode(publicBytes);
  const key = [...seed, ...publicBytes];
  const damaged = [...key];
  damaged[32] ^= 1;
  const org = {id: "chainproof-demo", name: "체험 조직"};
  let linked = false;
  let challengeRequests = 0;
  const message = "localhost wants you to sign in with your Solana account:\n" + address + "\n\nChainProof test wallet link";
  await page.route(/\/api\/session(?:\?.*)?$/, (route) => {
    const scoped = new URL(route.request().url()).searchParams.has("projectId");
    return route.fulfill({json: {
      userId: "test-requester", organizations: [org], csrfToken: "test-csrf",
      roles: scoped ? ["requester"] : [], permissions: scoped ? ["request", "view"] : [],
      wallets: linked ? [address] : [], projects: ["busan-demo", "other-test-project"],
    }});
  });
  await page.route("**/api/organizations/chainproof-demo/projects/*/controls/config", (route) => route.fulfill({json: {
    cluster: "localnet", categories: [], roles: {requester: address, approver: "approver", executor: "executor", auditor: "auditor"},
  }}));
  await page.route("**/api/wallets/challenge", (route) => {
    challengeRequests++;
    expect(route.request().postDataJSON()).toEqual({orgId: org.id, address});
    expect(route.request().headers()["x-csrf-token"]).toBe("test-csrf");
    return route.fulfill({json: {challengeId: "test-key-import", message}});
  });
  await page.route("**/api/wallets/link", (route) => {
    const body = route.request().postDataJSON();
    expect(body).toEqual({orgId: org.id, challengeId: "test-key-import", signature: expect.any(String)});
    expect(verify(null, Buffer.from(message), publicKey, Buffer.from(body.signature, "base64"))).toBe(true);
    expect(route.request().headers()["x-csrf-token"]).toBe("test-csrf");
    linked = true;
    return route.fulfill({status: 204});
  });

  await page.goto("/operations");
  await page.getByRole("button", {name: "프로젝트 열기"}).click();
  const panel = page.getByRole("region", {name: "테스트 키 파일 가져오기"});
  const input = panel.getByLabel("Solana 테스트 키 JSON");
  const upload = (bytes: number[]) => input.setInputFiles({name: "requester.local-keypair.json", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(bytes))});
  await upload(damaged);
  await expect(panel).toContainText("파일의 공개키가 서명 키에서 계산한 주소와 일치하지 않습니다.");
  expect(challengeRequests).toBe(0);
  await upload(key);
  await expect(panel).toContainText("Localnet · 기안자");
  await expect(panel.locator("code")).toHaveAttribute("title", address);
  expect(challengeRequests).toBe(0);
  await panel.getByRole("button", {name: "테스트 지갑 연결"}).click();
  await expect(panel).toContainText("현재 프로젝트에 테스트 지갑을 연결했습니다.");
  expect(challengeRequests).toBe(1);

  await page.getByRole("combobox", {name: "프로젝트", exact: true}).selectOption("other-test-project");
  await page.getByRole("button", {name: "프로젝트 열기"}).click();
  await expect(panel).toBeVisible();
  await expect(panel.getByRole("button", {name: "테스트 키 비활성화"})).toHaveCount(0);
  await expect(panel.locator("code")).toHaveCount(0);
  expect(challengeRequests).toBe(1);
});

test("delayed RPC selects the saved replay and names the change", async ({page, request}) => {
  const endpoint = "/api/projects/busan-demo/snapshot";
  const fixture = await (await request.get(endpoint + "?mode=replay")).json();
  const fallback = page.waitForRequest((response) => new URL(response.url()).searchParams.get("mode") === "replay");
  await page.route("**/api/projects/busan-demo/snapshot*", (route) => {
    if (new URL(route.request().url()).searchParams.get("mode") === "replay") return route.fulfill({json: fixture});
    return route.fulfill({json: {
      ...fixture, mode: "live", scenarioId: null, revision: "999",
      coverage: {...fixture.coverage, status: "delayed", complete: false},
    }});
  });
  await page.route("**/api/projects/busan-demo/stream", (route) => route.fulfill({
    contentType: "text/event-stream", body: "",
  }));
  await page.goto("/");
  await fallback;
  await expect(page.getByText("RPC 수집이 지연되어 저장된 관측 기록을 재생합니다.")).toBeVisible();
  await expect(page.getByRole("combobox", {name: "재생 위치"})).toBeVisible();
});
